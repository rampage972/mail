//! Stable GitHub releases; optional private-repository token is stored separately
//! in Windows Credential Manager. Mail credentials are never sent to GitHub.
use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const API: &str = "https://api.github.com/repos/rampage972/mail/releases/latest";
const DOWNLOAD_PREFIX: &str = "https://github.com/rampage972/mail/releases/download/";
const ASSET: &str = "rgmail-windows-x86_64.exe";
const MAX_BINARY: u64 = 100 * 1024 * 1024;
const NO_WINDOW: u32 = 0x08000000;

#[derive(Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
    url: Option<String>,
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Clone)]
pub struct Available {
    pub version: String,
    binary: Asset,
    checksum: Option<Asset>,
}
pub struct Prepared {
    staged: PathBuf,
    target: PathBuf,
    helper: PathBuf,
    hash: String,
}

fn client(timeout: u64) -> Result<Client> {
    let mut headers = reqwest::header::HeaderMap::new();
    match token_entry()?.get_password() {
        Ok(token) => {
            let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        Err(keyring::Error::NoEntry) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(Client::builder()
        .default_headers(headers)
        .https_only(true)
        .user_agent(concat!("RgMail/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout))
        .build()?)
}
fn token_entry() -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(
        "RgMail.GitHubUpdates",
        "rampage972/mail",
    )?)
}
pub fn save_token(value: &str) -> Result<()> {
    let value = value.trim();
    if value.is_empty() {
        bail!("Nhập token GitHub chỉ có quyền đọc Contents của repository mail");
    }
    reqwest::header::HeaderValue::from_str(&format!("Bearer {value}"))?;
    token_entry()?.set_password(value)?;
    Ok(())
}
pub fn remove_token() -> Result<()> {
    match token_entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
fn trusted_api_asset(url: &str) -> bool {
    url.strip_prefix("https://api.github.com/repos/rampage972/mail/releases/assets/")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
}
fn asset_request(client: &Client, asset: &Asset) -> Result<reqwest::blocking::RequestBuilder> {
    if let Some(url) = &asset.url {
        if !trusted_api_asset(url) {
            bail!("Địa chỉ API tệp cập nhật không hợp lệ");
        }
        Ok(client.get(url).header("Accept", "application/octet-stream"))
    } else {
        if !trusted_url(&asset.browser_download_url) {
            bail!("Địa chỉ tải cập nhật không hợp lệ");
        }
        Ok(client.get(&asset.browser_download_url))
    }
}
fn trusted_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some("github.com")
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.as_str().starts_with(DOWNLOAD_PREFIX)
        && parsed.query().is_none()
        && parsed.fragment().is_none()
}
fn select_release(release: Release, current: &str) -> Result<Option<Available>> {
    let version = Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .unwrap_or(&release.tag_name),
    )?;
    if release.draft
        || release.prerelease
        || !version.pre.is_empty()
        || !version.build.is_empty()
        || version <= Version::parse(current)?
    {
        return Ok(None);
    }
    let binary = release
        .assets
        .iter()
        .find(|a| a.name == ASSET)
        .context("Bản phát hành thiếu file Windows x64")?
        .clone();
    if binary.size < 2
        || binary.size > MAX_BINARY
        || !trusted_url(&binary.browser_download_url)
        || binary
            .url
            .as_deref()
            .is_some_and(|url| !trusted_api_asset(url))
    {
        bail!("File cập nhật không hợp lệ");
    }
    let checksum = release
        .assets
        .iter()
        .find(|a| {
            a.name == format!("{ASSET}.sha256")
                && a.size <= 8192
                && trusted_url(&a.browser_download_url)
        })
        .cloned();
    if binary
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .is_none()
        && checksum.is_none()
    {
        bail!("Bản phát hành thiếu mã SHA-256");
    }
    Ok(Some(Available {
        version: version.to_string(),
        binary,
        checksum,
    }))
}
pub fn check() -> Result<Option<Available>> {
    let client = client(20)?;
    let response = client
        .get(API)
        .header("Accept", "application/vnd.github+json")
        .send()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        if client
            .get("https://api.github.com/repos/rampage972/mail")
            .send()?
            .status()
            != reqwest::StatusCode::OK
        {
            bail!("Repository riêng tư hoặc token chưa có quyền đọc. Hãy lưu token GitHub trong phần Cập nhật.");
        }
        return Ok(None);
    }
    let mut bytes = Vec::new();
    response
        .error_for_status()?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 1024 * 1024 {
        bail!("Phản hồi cập nhật quá lớn");
    }
    select_release(serde_json::from_slice(&bytes)?, VERSION)
}
fn parse_hash(value: &str) -> Result<String> {
    let hash = value.split_whitespace().next().unwrap_or("");
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Mã SHA-256 không hợp lệ");
    }
    Ok(hash.to_ascii_lowercase())
}
fn verify(bytes: &[u8], expected: &str) -> Result<()> {
    if !bytes.starts_with(b"MZ") || format!("{:x}", Sha256::digest(bytes)) != parse_hash(expected)?
    {
        bail!("File cập nhật không đúng mã SHA-256 hoặc không phải chương trình Windows");
    }
    Ok(())
}
fn prepare(update: &Available) -> Result<Prepared> {
    let client = client(180)?;
    let hash = if let Some(hash) = update
        .binary
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
    {
        parse_hash(hash)?
    } else {
        let mut text = String::new();
        asset_request(&client, update.checksum.as_ref().context("Thiếu SHA-256")?)?
            .send()?
            .error_for_status()?
            .take(8193)
            .read_to_string(&mut text)?;
        if text.len() > 8192 {
            bail!("Tệp SHA-256 quá lớn");
        }
        parse_hash(&text)?
    };
    let mut bytes = Vec::new();
    asset_request(&client, &update.binary)?
        .send()?
        .error_for_status()?
        .take(MAX_BINARY + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != update.binary.size {
        bail!("Tải cập nhật chưa đầy đủ");
    }
    verify(&bytes, &hash)?;
    let target = std::env::current_exe()?.canonicalize()?;
    let parent = target.parent().context("Không tìm thấy thư mục ứng dụng")?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let staged = parent.join(format!(".rgmail-update-{nonce}.exe"));
    // Stage alongside the executable first: read-only install locations fail
    // before the running application is asked to exit.
    fs::write(&staged, &bytes).context("Không ghi được bản cập nhật vào thư mục ứng dụng")?;
    let helper_dir = std::env::temp_dir().join(format!("rgmail-updater-{nonce}"));
    let result = (|| {
        fs::create_dir(&helper_dir)?;
        let helper = helper_dir.join("updater.exe");
        fs::copy(&target, &helper)?;
        Ok(Prepared {
            staged: staged.clone(),
            target,
            helper,
            hash,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}
fn swap(staged: &Path, target: &Path, hash: &str) -> Result<()> {
    if staged.parent() != target.parent()
        || staged == target
        || !staged
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(".rgmail-update-"))
    {
        bail!("Đường dẫn cập nhật không hợp lệ");
    }
    verify(&fs::read(staged)?, hash)?;
    let backup = target.with_extension("previous.exe");
    if backup.exists() {
        fs::remove_file(&backup).context("Không thay được bản sao lưu cũ")?;
    }
    fs::rename(target, &backup).context("Không tạo được bản sao lưu ứng dụng")?;
    if let Err(error) = fs::rename(staged, target) {
        fs::rename(&backup, target).context("Không khôi phục được bản cũ")?;
        return Err(error.into());
    }
    Ok(())
}
pub fn run_helper(args: &[String]) -> Result<()> {
    use windows::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    if args.len() != 4 {
        bail!("Tham số cập nhật không hợp lệ");
    }
    let parent: u32 = args[0].parse()?;
    let target = PathBuf::from(&args[1]);
    let staged = PathBuf::from(&args[2]);
    let result = (|| {
        unsafe {
            match OpenProcess(PROCESS_SYNCHRONIZE, false, parent) {
                Ok(handle) => {
                    let waited = WaitForSingleObject(handle, 120_000);
                    let _ = CloseHandle(handle);
                    if waited != WAIT_OBJECT_0 {
                        bail!("Ứng dụng chưa đóng; bản cập nhật chưa được cài");
                    }
                }
                Err(error)
                    if error.code()
                        == windows::core::HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) => {}
                Err(error) => return Err(error.into()),
            }
        }
        swap(&staged, &target, &args[3])
    })();
    if let Err(error) = &result {
        let _ = fs::write(
            target.with_extension("update-error.txt"),
            format!("Cập nhật thất bại: {error:#}"),
        );
    }
    // On a failed swap the original binary has been retained/restored.
    if target.is_file() {
        if let Err(error) = Command::new(&target).creation_flags(NO_WINDOW).spawn() {
            let backup = target.with_extension("previous.exe");
            if result.is_ok() && backup.is_file() {
                let _ = fs::remove_file(&target);
                fs::rename(&backup, &target)?;
                fs::write(
                    target.with_extension("update-error.txt"),
                    format!("Không khởi động được bản mới; đã khôi phục bản cũ: {error}"),
                )?;
                Command::new(&target).creation_flags(NO_WINDOW).spawn()?;
            } else {
                return Err(error.into());
            }
        }
    }
    result
}

enum Event {
    Checked(Result<Option<Available>, String>),
    Prepared(Result<Prepared, String>),
}
pub struct Updater {
    pub available: Option<Available>,
    pub notice: String,
    pub busy: bool,
    output: Option<Receiver<Event>>,
    next: Instant,
    prepared: Option<Prepared>,
}
impl Default for Updater {
    fn default() -> Self {
        Self {
            available: None,
            notice: String::new(),
            busy: false,
            output: None,
            next: Instant::now() + Duration::from_secs(30),
            prepared: None,
        }
    }
}
impl Updater {
    pub fn recover_notice(&mut self) {
        self.notice = std::env::current_exe()
            .ok()
            .and_then(|p| {
                let receipt = p.with_extension("update-error.txt");
                let message = fs::read_to_string(&receipt).ok();
                if message.is_some() {
                    let _ = fs::remove_file(receipt);
                }
                message
            })
            .unwrap_or_default();
    }
    pub fn check(&mut self, ctx: &eframe::egui::Context) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = "Đang kiểm tra phiên bản mới…".into();
        self.next = Instant::now() + Duration::from_secs(6 * 3600);
        let (tx, rx) = mpsc::channel();
        self.output = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Checked(check().map_err(|e| format!("{e:#}"))));
            ctx.request_repaint();
        });
    }
    pub fn download(&mut self, ctx: &eframe::egui::Context) {
        if self.busy {
            return;
        }
        let Some(update) = self.available.clone() else {
            return;
        };
        self.busy = true;
        self.notice = "Đang tải và xác minh bản cập nhật…".into();
        let (tx, rx) = mpsc::channel();
        self.output = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Prepared(
                prepare(&update).map_err(|e| format!("{e:#}")),
            ));
            ctx.request_repaint();
        });
    }
    pub fn tick(&mut self, ctx: &eframe::egui::Context, enabled: bool) {
        if !enabled {
            return;
        }
        if let Some(event) = self.output.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.output = None;
            self.busy = false;
            match event {
                Event::Checked(Ok(available)) => {
                    self.notice = if available.is_some() {
                        "Có phiên bản mới".into()
                    } else {
                        format!("Bạn đang dùng phiên bản mới nhất ({VERSION})")
                    };
                    self.available = available;
                }
                Event::Prepared(Ok(prepared)) => {
                    self.prepared = Some(prepared);
                    self.notice = "Đã tải xong, sẵn sàng khởi động lại".into();
                }
                Event::Checked(Err(error)) | Event::Prepared(Err(error)) => {
                    self.notice = format!("Chưa cập nhật được: {error}")
                }
            }
        }
        if !self.busy && self.prepared.is_none() && Instant::now() >= self.next {
            self.check(ctx);
        }
    }
    pub fn ready(&self) -> bool {
        self.prepared.is_some()
    }
    pub fn install(&mut self) -> Result<()> {
        let plan = self
            .prepared
            .as_ref()
            .context("Chưa tải xong bản cập nhật")?;
        Command::new(&plan.helper)
            .arg("--apply-update")
            .arg(std::process::id().to_string())
            .arg(&plan.target)
            .arg(&plan.staged)
            .arg(&plan.hash)
            .creation_flags(NO_WINDOW)
            .spawn()
            .context("Không chạy được trình cập nhật")?;
        self.prepared = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: ASSET.into(),
                browser_download_url: format!("{DOWNLOAD_PREFIX}{tag}/{ASSET}"),
                size: 3,
                digest: Some(format!("sha256:{}", "0".repeat(64))),
                url: Some("https://api.github.com/repos/rampage972/mail/releases/assets/1".into()),
            }],
        }
    }
    #[test]
    fn stable_versions_only_and_numeric_ordering() {
        assert!(select_release(release("v0.10.0"), "0.2.0")
            .unwrap()
            .is_some());
        for tag in ["v0.1.0", "v0.2.0", "v0.3.0-beta.1"] {
            assert!(select_release(release(tag), "0.2.0").unwrap().is_none());
        }
        let mut draft = release("v1.0.0");
        draft.draft = true;
        assert!(select_release(draft, "0.2.0").unwrap().is_none());
    }
    #[test]
    fn rejects_wrong_hosts_and_missing_checksums() {
        for url in [
            "http://github.com/rampage972/mail/releases/download/v1/a.exe",
            "https://github.com/other/mail/releases/download/v1/a.exe",
            "https://github.com.evil.test/rampage972/mail/releases/download/v1/a.exe",
            "https://github.com/rampage972/mail/releases/download/../../../../elsewhere.exe",
        ] {
            let mut r = release("v1.0.0");
            r.assets[0].browser_download_url = url.into();
            assert!(select_release(r, "0.2.0").is_err());
        }
        let mut r = release("v1.0.0");
        r.assets[0].digest = None;
        assert!(select_release(r, "0.2.0").is_err());
        assert!(verify(b"MZdata", &"0".repeat(64)).is_err());
        assert!(parse_hash("not-a-hash").is_err());
    }
    #[test]
    fn private_assets_never_send_credentials_to_other_hosts() {
        assert!(trusted_api_asset(
            "https://api.github.com/repos/rampage972/mail/releases/assets/123"
        ));
        for url in [
            "https://evil.example/assets/123",
            "https://api.github.com/repos/other/mail/releases/assets/123",
            "https://api.github.com/repos/rampage972/mail/releases/assets/123?x=1",
            "http://api.github.com/repos/rampage972/mail/releases/assets/123",
        ] {
            assert!(!trusted_api_asset(url));
        }
        let client = Client::new();
        let mut asset = release("v1.0.0").assets.remove(0);
        asset.url = Some("https://evil.example/file.exe".into());
        assert!(asset_request(&client, &asset).is_err());
    }
    #[test]
    fn swap_keeps_backup_and_corrupt_download_does_not_touch_installed_binary() {
        let dir = std::env::temp_dir().join(format!(
            "rgmail-swap-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let target = dir.join("rgmail.exe");
        let staged = dir.join(".rgmail-update-test.exe");
        fs::write(&target, b"old").unwrap();
        fs::write(&staged, b"MZnew").unwrap();
        assert!(swap(&staged, &target, &"0".repeat(64)).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old");
        let hash = format!("{:x}", Sha256::digest(b"MZnew"));
        swap(&staged, &target, &hash).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"MZnew");
        assert_eq!(
            fs::read(target.with_extension("previous.exe")).unwrap(),
            b"old"
        );
        for file in [target.clone(), target.with_extension("previous.exe")] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
