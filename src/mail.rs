use crate::config::Settings;
use anyhow::{bail, Context, Result};
use imap::types::Flag;
use mailparse::MailHeaderMap;
use native_tls::{TlsConnector, TlsStream};
use std::{
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};
use unicode_normalization::UnicodeNormalization;

pub type Session = imap::Session<TlsStream<TcpStream>>;
pub const PAGE_SIZE: usize = 150;
const BODY_LIMIT: u32 = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct Header {
    pub uid: u32,
    pub from: String,
    pub subject: String,
    pub date: String,
    pub unread: bool,
}

#[derive(Clone)]
pub struct Snapshot {
    pub folder: String,
    pub headers: Vec<Header>,
    pub unread: usize,
    pub total: u32,
    pub validity: u32,
    pub next_uid: u32,
    pub unseen_uids: Vec<u32>,
}

pub struct Body {
    pub uid: u32,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub date: String,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
}

#[derive(Clone)]
pub struct Attachment {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    /// Exact server mailbox name, kept separate from its decoded display name.
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub parent: Option<String>,
    pub selectable: bool,
    pub trash: bool,
    pub sent: bool,
}

impl Folder {
    pub fn inbox() -> Self {
        Self {
            path: "INBOX".into(),
            name: "Hộp thư đến".into(),
            depth: 0,
            parent: None,
            selectable: true,
            trash: false,
            sent: false,
        }
    }
}

fn folder_parent(path: &str, delimiter: Option<&str>) -> Option<String> {
    let (parent, _) = path.rsplit_once(delimiter.filter(|d| !d.is_empty())?)?;
    if parent.is_empty() {
        None
    } else if parent.eq_ignore_ascii_case("INBOX") {
        Some("INBOX".into())
    } else {
        Some(parent.into())
    }
}

pub fn folders<T: std::io::Read + std::io::Write>(
    session: &mut imap::Session<T>,
) -> Result<Vec<Folder>> {
    let names = session.list(Some(""), Some("*"))?;
    let mut folders: Vec<Folder> = names
        .iter()
        .filter(|n| !n.name().is_empty())
        .map(|name| {
            let attributes = name.attributes().iter().filter_map(|attribute| match attribute { imap::types::NameAttribute::Custom(value) => Some(value.to_ascii_lowercase()), _ => None }).collect::<Vec<_>>().join(" ");
            let decoded = decode_folder_name(name.name());
            let leaf = name
                .delimiter()
                .and_then(|d| decoded.rsplit(d).next())
                .unwrap_or(&decoded);
            let title = folder_title(name.name(), leaf, &attributes);
            Folder {
                path: if name.name().eq_ignore_ascii_case("INBOX") { "INBOX".into() } else { name.name().into() },
                trash: title == "Thùng rác",
                sent: attributes.split_whitespace().any(|attribute| attribute == "\\sent"),
                name: display_text(&title),
                parent: folder_parent(name.name(), name.delimiter()),
                depth: name
                    .delimiter()
                    .map(|d| decoded.matches(d).count())
                    .unwrap_or(0),
                selectable: !name.attributes().iter().any(|attribute| matches!(attribute, imap::types::NameAttribute::NoSelect) || matches!(attribute, imap::types::NameAttribute::Custom(value) if value.eq_ignore_ascii_case("\\Noselect"))),
            }
        })
        .collect();
    // LIST may omit non-selectable ancestors. Keep their exact wire paths so
    // the tree also works with '.', '/' and server-specific delimiters.
    for name in names.iter() {
        let Some(delimiter) = name.delimiter().filter(|d| !d.is_empty()) else {
            continue;
        };
        let mut path = name.name();
        while let Some((parent, _)) = path.rsplit_once(delimiter) {
            if parent.is_empty() {
                break;
            }
            if !folders.iter().any(|f| {
                f.path == parent || (f.path == "INBOX" && parent.eq_ignore_ascii_case("INBOX"))
            }) {
                folders.push(Folder {
                    path: parent.into(),
                    name: display_text(&decode_folder_name(
                        parent.rsplit(delimiter).next().unwrap_or(parent),
                    )),
                    depth: parent.matches(delimiter).count(),
                    parent: folder_parent(parent, Some(delimiter)),
                    selectable: false,
                    trash: false,
                    sent: false,
                });
            }
            path = parent;
        }
    }
    if !folders.iter().any(|f| f.path.eq_ignore_ascii_case("INBOX")) {
        folders.push(Folder::inbox());
    }
    folders.sort_by(|a, b| {
        let rank = |f: &Folder| {
            if f.path.eq_ignore_ascii_case("INBOX") {
                0
            } else {
                1
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
    });
    folders.dedup_by(|a, b| a.path == b.path);
    Ok(folders)
}

fn folder_title(path: &str, leaf: &str, flags: &str) -> String {
    if path.eq_ignore_ascii_case("INBOX") {
        return "Hộp thư đến".into();
    }
    let lower = leaf.to_lowercase();
    if flags.contains("\\sent")
        || [
            "sent",
            "sent items",
            "sent messages",
            "sent mail",
            "sentmail",
            "đã gửi",
            "thư đã gửi",
            "mục đã gửi",
        ]
        .contains(&lower.as_str())
    {
        "Đã gửi".into()
    } else if flags.contains("\\drafts") || ["drafts", "draft"].contains(&lower.as_str()) {
        "Thư nháp".into()
    } else if flags.contains("\\trash")
        || ["trash", "deleted items", "deleted messages"].contains(&lower.as_str())
    {
        "Thùng rác".into()
    } else if flags.contains("\\junk") || ["junk", "junk e-mail", "spam"].contains(&lower.as_str())
    {
        "Thư rác".into()
    } else if flags.contains("\\archive") || ["archive", "archives"].contains(&lower.as_str()) {
        "Lưu trữ".into()
    } else {
        leaf.into()
    }
}

pub fn decode_folder_name(raw: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let mut result = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        let encoded = &rest[start + 1..];
        let Some(end) = encoded.find('-') else {
            result.push_str(&rest[start..]);
            return display_text(&result);
        };
        if end == 0 {
            result.push('&');
        } else {
            let mut b64 = encoded[..end].replace(',', "/");
            while !b64.len().is_multiple_of(4) {
                b64.push('=');
            }
            let decoded = STANDARD
                .decode(b64)
                .ok()
                .filter(|b| b.len().is_multiple_of(2))
                .and_then(|bytes| {
                    let units: Vec<u16> = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_be_bytes([b[0], b[1]]))
                        .collect();
                    String::from_utf16(&units).ok()
                });
            result.push_str(decoded.as_deref().unwrap_or(&rest[start..start + end + 2]));
        }
        rest = &encoded[end + 1..];
    }
    result.push_str(rest);
    display_text(&result)
}

/// egui does not shape decomposed Vietnamese marks like a browser does.
/// Normalize display strings without changing server identifiers or file bytes.
pub fn display_text(value: &str) -> String {
    value.nfc().collect()
}

pub fn attachment_filename(value: &str) -> String {
    let leaf = value.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = display_text(leaf)
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(180)
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.');
    if cleaned.is_empty() {
        return "attachment.bin".into();
    }
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    if [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ]
    .contains(&stem.as_str())
    {
        format!("_{cleaned}")
    } else {
        cleaned.into()
    }
}
#[derive(Clone, Default)]
pub struct Draft {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
}

#[cfg(test)]
mod outgoing_tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            email: "sender@example.com".into(),
            ..Default::default()
        }
    }

    #[test]
    fn cc_bcc_envelope_and_attachment_mime_round_trip() {
        let draft = Draft {
            to: "\"Doe, Jane\" <jane@example.com>; other@example.com".into(),
            cc: "copy@example.com".into(),
            bcc: "hidden@example.com".into(),
            subject: "Kế hoạch".into(),
            text: "Nội dung tiếng Việt".into(),
            attachments: vec![
                Attachment {
                    name: "Kế hoạch.bin".into(),
                    data: vec![0, 255, 128, 13, 10],
                },
                Attachment {
                    name: "empty.txt".into(),
                    data: vec![],
                },
            ],
        };
        let message = outgoing_message(&settings(), &draft).unwrap();
        let recipients: Vec<_> = message
            .envelope()
            .to()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(recipients.len(), 4);
        assert!(recipients.contains(&"hidden@example.com".to_owned()));
        let raw = message.formatted();
        assert!(!String::from_utf8_lossy(&raw).contains("hidden@example.com"));
        let parsed = mailparse::parse_mail(&raw).unwrap();
        assert_eq!(
            parsed.headers.get_first_value("Cc").unwrap(),
            "copy@example.com"
        );
        assert!(parsed.headers.get_first_value("Bcc").is_none());
        assert_eq!(parsed.ctype.mimetype, "multipart/mixed");
        assert_eq!(parsed.subparts[0].get_body().unwrap().trim(), draft.text);
        for (part, attachment) in parsed.subparts[1..].iter().zip(&draft.attachments) {
            assert_eq!(part.get_body_raw().unwrap(), attachment.data);
            assert_eq!(
                part.get_content_disposition().disposition,
                mailparse::DispositionType::Attachment
            );
            assert_eq!(
                part.get_content_disposition().params.get("filename"),
                Some(&attachment.name)
            );
        }
    }

    #[test]
    fn cc_or_bcc_alone_can_receive_and_invalid_addresses_are_rejected() {
        for field in ["Cc", "Bcc"] {
            let mut draft = Draft::default();
            if field == "Cc" {
                draft.cc = "copy@example.com".into();
            } else {
                draft.bcc = "hidden@example.com".into();
            }
            assert_eq!(
                outgoing_message(&settings(), &draft)
                    .unwrap()
                    .envelope()
                    .to()
                    .len(),
                1
            );
            if field == "Cc" {
                draft.cc = "bad address".into();
            } else {
                draft.bcc = "bad address".into();
            }
            assert!(outgoing_message(&settings(), &draft)
                .unwrap_err()
                .to_string()
                .contains(field));
        }
        assert!(outgoing_message(&settings(), &Draft::default()).is_err());
    }

    #[test]
    fn plain_mail_uses_utf8_and_all_new_draft_fields_protect_updates() {
        let draft = Draft {
            to: "one@example.com".into(),
            text: "Tiếng Việt".into(),
            ..Default::default()
        };
        let raw = outgoing_message(&settings(), &draft).unwrap().formatted();
        let parsed = mailparse::parse_mail(&raw).unwrap();
        assert_eq!(parsed.ctype.charset, "utf-8");
        assert_eq!(parsed.get_body().unwrap().trim(), draft.text);
        assert!(Draft::default().is_empty());
        assert!(!Draft {
            cc: "copy@example.com".into(),
            ..Default::default()
        }
        .is_empty());
        assert!(!Draft {
            bcc: "hidden@example.com".into(),
            ..Default::default()
        }
        .is_empty());
        assert!(!Draft {
            attachments: vec![Attachment {
                name: "empty.txt".into(),
                data: vec![]
            }],
            ..Default::default()
        }
        .is_empty());
    }
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.to.is_empty()
            && self.cc.is_empty()
            && self.bcc.is_empty()
            && self.subject.is_empty()
            && self.text.is_empty()
            && self.attachments.is_empty()
    }
}

pub(crate) fn connect_tls(settings: &Settings) -> Result<TlsStream<TcpStream>> {
    let host = settings.imap_host.trim();
    let addresses: Vec<_> = (host, settings.imap_port)
        .to_socket_addrs()
        .context("Không phân giải được máy chủ IMAP")?
        .collect();
    let mut stream = None;
    for addr in addresses {
        if let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
            stream = Some(s);
            break;
        }
    }
    let stream = stream.context("Không kết nối được IMAP. Kiểm tra máy chủ, cổng và VPN.")?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(20)))?;
    let tls = TlsConnector::new()?
        .connect(host, stream)
        .context("Kết nối TLS thất bại. Kiểm tra chứng chỉ máy chủ.")?;
    Ok(tls)
}

pub fn connect(settings: &Settings) -> Result<Session> {
    let mut client = imap::Client::new(connect_tls(settings)?);
    client
        .read_greeting()
        .context("Máy chủ không trả lời IMAP")?;
    let password = settings.password()?;
    client
        .login(settings.login(), password.as_str())
        .map_err(|_| {
            anyhow::anyhow!("Đăng nhập IMAP thất bại. Kiểm tra tài khoản/mật khẩu và quyền IMAP.")
        })
}

pub fn snapshot(session: &mut Session, folder: &str, load_headers: bool) -> Result<Snapshot> {
    let mailbox = session.select(folder)?;
    let validity = mailbox
        .uid_validity
        .context("Máy chủ không trả UIDVALIDITY")?;
    let unseen_uids: Vec<_> = session.uid_search("UNSEEN")?.into_iter().collect();
    let mut headers = Vec::new();
    if load_headers && mailbox.exists > 0 {
        let start = mailbox.exists.saturating_sub(PAGE_SIZE as u32 - 1).max(1);
        let fetched = session.fetch(
            format!("{start}:*"),
            "(UID FLAGS BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)])",
        )?;
        for item in fetched.iter() {
            let Some(uid) = item.uid else {
                continue;
            };
            let raw = item.header().unwrap_or_default();
            let (parsed, _) = mailparse::parse_headers(raw)?;
            headers.push(Header {
                uid,
                from: parsed
                    .get_first_value("From")
                    .map(|s| display_text(&s))
                    .unwrap_or_else(|| "Không rõ người gửi".into()),
                subject: parsed
                    .get_first_value("Subject")
                    .map(|s| display_text(&s))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "(Không có tiêu đề)".into()),
                date: parsed.get_first_value("Date").unwrap_or_default(),
                unread: !item.flags().contains(&Flag::Seen),
            });
        }
        headers.sort_by_key(|m| std::cmp::Reverse(m.uid));
    }
    // UIDNEXT is the watermark, not the number of messages (expunges create gaps).
    let next_uid = mailbox.uid_next.context("Máy chủ không trả UIDNEXT")?;
    Ok(Snapshot {
        folder: folder.into(),
        unread: unseen_uids.len(),
        headers,
        total: mailbox.exists,
        validity,
        next_uid,
        unseen_uids,
    })
}

fn verify_mailbox<T: std::io::Read + std::io::Write>(
    session: &mut imap::Session<T>,
    folder: &str,
    validity: u32,
) -> Result<()> {
    if session.select(folder)?.uid_validity != Some(validity) {
        bail!("Hộp thư đã thay đổi trên máy chủ. Hãy đồng bộ lại trước khi mở thư.");
    }
    Ok(())
}

pub fn mark(
    session: &mut Session,
    folder: &str,
    validity: u32,
    uid: u32,
    unread: bool,
) -> Result<()> {
    verify_mailbox(session, folder, validity)?;
    session.uid_store(
        uid.to_string(),
        if unread {
            "-FLAGS.SILENT (\\Seen)"
        } else {
            "+FLAGS.SILENT (\\Seen)"
        },
    )?;
    Ok(())
}

pub fn mark_read<T: std::io::Read + std::io::Write>(
    session: &mut imap::Session<T>,
    folder: &str,
    validity: u32,
    selected: Option<&[u32]>,
) -> Result<usize> {
    verify_mailbox(session, folder, validity)?;
    let mut uids: Vec<u32> = match selected {
        Some(uids) => uids.iter().copied().filter(|uid| *uid > 0).collect(),
        None => session.uid_search("UNSEEN")?.into_iter().collect(),
    };
    uids.sort_unstable();
    uids.dedup();
    for batch in uids.chunks(200) {
        let set = batch
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        session.uid_store(set, "+FLAGS.SILENT (\\Seen)")?;
    }
    Ok(uids.len())
}

/// Move selected UIDs safely, retaining the source when the server cannot expunge only those UIDs.
pub fn move_messages<T: std::io::Read + std::io::Write>(
    session: &mut imap::Session<T>,
    folder: &str,
    validity: u32,
    selected: &[u32],
    destination: &str,
) -> Result<usize> {
    if destination == folder || destination.is_empty() || destination.chars().any(char::is_control)
    {
        bail!("Chọn một thư mục đích khác hợp lệ.");
    }
    delete(session, folder, validity, selected, Some(destination))
}

/// Move selected messages to Trash, or expunge only those UIDs in Trash.
/// Never use plain EXPUNGE: it could remove other clients' deleted messages.
pub fn delete<T: std::io::Read + std::io::Write>(
    session: &mut imap::Session<T>,
    folder: &str,
    validity: u32,
    selected: &[u32],
    trash: Option<&str>,
) -> Result<usize> {
    let mut uids: Vec<_> = selected.iter().copied().filter(|uid| *uid > 0).collect();
    uids.sort_unstable();
    uids.dedup();
    if uids.is_empty() {
        return Ok(0);
    }
    verify_mailbox(session, folder, validity)?;
    let capabilities = session.capabilities()?;
    let can_move = capabilities.has_str("MOVE");
    let can_expunge = capabilities.has_str("UIDPLUS");
    drop(capabilities);
    let destination = trash.filter(|path| *path != folder);
    if (!can_move || destination.is_none()) && !can_expunge {
        bail!("Máy chủ chưa hỗ trợ MOVE hoặc UIDPLUS để xoá riêng các thư đã chọn. Hãy xoá qua webmail.");
    }
    for batch in uids.chunks(200) {
        let set = batch
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        if let Some(destination) = destination {
            if can_move {
                session.uid_mv(&set, destination)?;
                continue;
            }
            // imap 2.x quotes MOVE destinations but uid_copy expects the caller
            // to quote mailbox names, including spaces, quotes and backslashes.
            if destination.chars().any(|c| c.is_control()) {
                bail!("Tên Thùng rác không hợp lệ");
            }
            let quoted = format!(
                "\"{}\"",
                destination.replace('\\', "\\\\").replace('"', "\\\"")
            );
            session.uid_copy(&set, quoted)?;
        }
        session.uid_store(&set, "+FLAGS.SILENT (\\Deleted)")?;
        session.uid_expunge(&set)?;
    }
    Ok(uids.len())
}

pub fn read(session: &mut Session, folder: &str, validity: u32, uid: u32) -> Result<Body> {
    verify_mailbox(session, folder, validity)?;
    {
        let sizes = session.uid_fetch(uid.to_string(), "RFC822.SIZE")?;
        let item = sizes
            .iter()
            .find(|f| f.uid == Some(uid))
            .context("Thư đã bị xóa hoặc di chuyển")?;
        if item.size.unwrap_or(BODY_LIMIT + 1) > BODY_LIMIT {
            bail!("Thư lớn hơn 8 MB. Vui lòng mở qua webmail.");
        }
    }
    let body = {
        let messages = session.uid_fetch(uid.to_string(), "BODY.PEEK[]")?;
        let item = messages
            .iter()
            .find(|f| f.uid == Some(uid))
            .context("Không tìm thấy thư")?;
        let raw = item.body().context("Máy chủ không trả nội dung thư")?;
        parse_body(uid, raw)?
    };
    session.uid_store(uid.to_string(), "+FLAGS.SILENT (\\Seen)")?;
    Ok(body)
}

/// Fetch a small message prefix without setting \Seen or downloading whole attachments.
pub fn notification_preview<T: std::io::Read + std::io::Write>(
    session: &mut imap::Session<T>,
    validity: u32,
    uid: u32,
) -> Result<String> {
    verify_mailbox(session, "INBOX", validity)?;
    let messages = session.uid_fetch(uid.to_string(), "BODY.PEEK[]<0.16384>")?;
    let raw = messages
        .iter()
        .find(|message| message.uid == Some(uid))
        .and_then(|message| message.body())
        .context("Không có bản xem trước thư")?;
    preview_from_raw(raw)
}

fn decoded_text(mail: &mailparse::ParsedMail<'_>) -> Result<String> {
    let bytes = mail.get_body_raw()?;
    let charset = mail.ctype.charset.to_ascii_lowercase();
    // Some senders emit UTF-8 bytes with missing/default ASCII or Western headers.
    // Prefer losslessly valid UTF-8 in that case; preserve other declared encodings.
    if [
        "us-ascii",
        "ascii",
        "iso-8859-1",
        "latin1",
        "windows-1252",
        "utf-8",
        "utf8",
    ]
    .contains(&charset.as_str())
    {
        if let Ok(text) = std::str::from_utf8(&bytes) {
            return Ok(display_text(text));
        }
    }
    Ok(display_text(&mail.get_body()?))
}

fn preview_from_raw(raw: &[u8]) -> Result<String> {
    fn text_part(mail: &mailparse::ParsedMail<'_>, kind: &str, truncated: bool) -> Option<String> {
        let disposition = mail.get_content_disposition();
        if disposition.disposition == mailparse::DispositionType::Attachment
            || disposition.params.contains_key("filename")
            || mail.ctype.params.contains_key("name")
        {
            return None;
        }
        if mail.ctype.mimetype == kind {
            if truncated
                && [
                    "us-ascii",
                    "ascii",
                    "iso-8859-1",
                    "latin1",
                    "windows-1252",
                    "utf-8",
                    "utf8",
                ]
                .contains(&mail.ctype.charset.to_ascii_lowercase().as_str())
            {
                use base64::Engine;
                let bytes = mail.get_body_raw().ok().or_else(|| {
                    if let mailparse::body::Body::Base64(body) = mail.get_body_encoded() {
                        let mut encoded: Vec<_> = body
                            .get_raw()
                            .iter()
                            .copied()
                            .filter(|byte| !byte.is_ascii_whitespace())
                            .collect();
                        encoded.truncate(encoded.len() / 4 * 4);
                        base64::engine::general_purpose::STANDARD
                            .decode(&encoded)
                            .ok()
                    } else {
                        None
                    }
                });
                if let Some(bytes) = bytes {
                    let end = match std::str::from_utf8(&bytes) {
                        Ok(_) => bytes.len(),
                        Err(error) if error.error_len().is_none() => error.valid_up_to(),
                        Err(_) => 0,
                    };
                    if end > 0 && !bytes[..end].contains(&0) {
                        return std::str::from_utf8(&bytes[..end]).ok().map(display_text);
                    }
                }
            }
            return decoded_text(mail).ok();
        }
        mail.subparts
            .iter()
            .find_map(|part| text_part(part, kind, truncated))
    }
    let mail = mailparse::parse_mail(raw)?;
    let text = text_part(&mail, "text/plain", raw.len() >= 16384)
        .or_else(|| {
            text_part(&mail, "text/html", raw.len() >= 16384).map(|html| {
                let html = crate::html_mail::sanitize(&html);
                html2text::from_read(html.as_bytes(), 120).unwrap_or_default()
            })
        })
        .unwrap_or_default();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut result: String = text.chars().take(220).collect();
    if text.chars().count() > 220 {
        result.push('…');
    }
    Ok(result)
}

fn extract_parts(
    mail: &mailparse::ParsedMail<'_>,
    plain: &mut Vec<String>,
    html: &mut Vec<String>,
    attachments: &mut Vec<Attachment>,
    inline: &mut Vec<(String, String)>,
) -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let disposition = mail.get_content_disposition();
    if ["image/png", "image/jpeg", "image/gif", "image/webp"]
        .contains(&mail.ctype.mimetype.as_str())
        && disposition.disposition != mailparse::DispositionType::Attachment
    {
        if let Some(id) = mail.headers.get_first_value("Content-ID") {
            if let Ok(bytes) = mail.get_body_raw() {
                if bytes.len() <= 2 * 1024 * 1024 && inline.len() < 16 {
                    inline.push((
                        id.trim()
                            .trim_start_matches('<')
                            .trim_end_matches('>')
                            .into(),
                        format!(
                            "data:{};base64,{}",
                            mail.ctype.mimetype,
                            STANDARD.encode(bytes)
                        ),
                    ));
                    return Ok(());
                }
            }
        }
    }
    let filename = disposition
        .params
        .get("filename")
        .or_else(|| mail.ctype.params.get("name"));
    if disposition.disposition == mailparse::DispositionType::Attachment || filename.is_some() {
        let name = filename.cloned().unwrap_or_else(|| "attachment.bin".into());
        attachments.push(Attachment {
            name: display_text(&name),
            data: mail
                .get_body_raw()
                .with_context(|| format!("Không giải mã được tệp {name}"))?,
        });
        return Ok(());
    }
    if mail.subparts.is_empty() {
        if let Ok(text) = decoded_text(mail) {
            match mail.ctype.mimetype.as_str() {
                "text/plain" => plain.push(text),
                "text/html" => html.push(text),
                _ => {}
            }
        }
    } else {
        for part in &mail.subparts {
            extract_parts(part, plain, html, attachments, inline)?;
        }
    }
    Ok(())
}

fn parse_body(uid: u32, raw: &[u8]) -> Result<Body> {
    let parsed = mailparse::parse_mail(raw).context("Không đọc được định dạng MIME")?;
    let (mut plain, mut html, mut attachments) = (Vec::new(), Vec::new(), Vec::new());
    let mut inline = Vec::new();
    extract_parts(
        &parsed,
        &mut plain,
        &mut html,
        &mut attachments,
        &mut inline,
    )?;
    let html = if html.is_empty() {
        None
    } else {
        let mut source = html.join("\n");
        for (id, data) in inline {
            source = source.replace(&format!("cid:{id}"), &data);
        }
        Some(crate::html_mail::sanitize(&source))
    };
    let text = if !plain.is_empty() {
        plain.join("\n\n")
    } else if let Some(html) = &html {
        html2text::from_read(html.as_bytes(), 100)
            .unwrap_or_else(|_| "Không chuyển đổi được nội dung HTML.".into())
    } else {
        "Thư không có nội dung văn bản.".into()
    };
    Ok(Body {
        uid,
        text: display_text(&text),
        html,
        attachments,
        from: display_text(&parsed.headers.get_first_value("From").unwrap_or_default()),
        to: display_text(&parsed.headers.get_first_value("To").unwrap_or_default()),
        subject: parsed
            .headers
            .get_first_value("Subject")
            .map(|s| display_text(&s))
            .unwrap_or_else(|| "(Không có tiêu đề)".into()),
        date: parsed.headers.get_first_value("Date").unwrap_or_default(),
    })
}

pub fn outgoing_message(settings: &Settings, draft: &Draft) -> Result<lettre::Message> {
    let mut builder = lettre::Message::builder().from(lettre::message::Mailbox::new(
        (!settings.display_name.is_empty()).then(|| settings.display_name.clone()),
        settings.email.parse()?,
    ));
    let mut count = 0;
    for (label, addresses) in [("Đến", &draft.to), ("Cc", &draft.cc), ("Bcc", &draft.bcc)] {
        // The parser preserves quoted display names containing commas.
        let addresses = addresses.replace(';', ",");
        if !addresses.trim().is_empty() {
            let mailboxes: lettre::message::Mailboxes = addresses
                .parse()
                .with_context(|| format!("Địa chỉ {label} không hợp lệ"))?;
            for mailbox in mailboxes {
                builder = match label {
                    "Cc" => builder.cc(mailbox),
                    "Bcc" => builder.bcc(mailbox),
                    _ => builder.to(mailbox),
                };
                count += 1;
            }
        }
    }
    if count == 0 {
        bail!("Nhập ít nhất một người nhận.");
    }
    use lettre::message::{header::ContentType, MultiPart, SinglePart};
    let text = SinglePart::builder()
        .header(ContentType::TEXT_PLAIN)
        .body(draft.text.clone());
    let builder = builder.message_id(None).subject(&draft.subject);
    if draft.attachments.is_empty() {
        Ok(builder.singlepart(text)?)
    } else {
        if draft
            .attachments
            .iter()
            .map(|a| a.data.len())
            .sum::<usize>()
            > crate::attachments::OUTGOING_LIMIT
        {
            bail!("Tổng tệp đính kèm vượt quá 18 MiB.");
        }
        let mut mixed = MultiPart::mixed().singlepart(text);
        for attachment in &draft.attachments {
            mixed = mixed.singlepart(
                lettre::message::Attachment::new(attachment.name.clone()).body(
                    attachment.data.clone(),
                    ContentType::parse("application/octet-stream")?,
                ),
            );
        }
        Ok(builder.multipart(mixed)?)
    }
}

pub fn send(settings: &Settings, draft: &Draft) -> Result<crate::sent_store::SentCopy> {
    use lettre::{transport::smtp::authentication::Credentials, SmtpTransport, Transport};
    if settings.smtp_host.trim().is_empty() {
        bail!("Thiết lập máy chủ SMTP trước khi gửi thư.");
    }
    let message = outgoing_message(settings, draft)?;
    let password = settings.password()?;
    let transport = if settings.smtp_starttls {
        SmtpTransport::starttls_relay(settings.smtp_host.trim())?
    } else {
        SmtpTransport::relay(settings.smtp_host.trim())?
    }
    .port(settings.smtp_port)
    .timeout(Some(Duration::from_secs(25)))
    .credentials(Credentials::new(
        settings.login().into(),
        password.to_string(),
    ))
    .build();
    crate::sent_store::stage_and_send(
        &crate::sent_store::directory(settings)?,
        &message,
        |message| {
            transport
                .send(message)
                .context("Gửi SMTP thất bại; kiểm tra SMTP hoặc liên hệ quản trị mail")?;
            Ok(())
        },
    )
}

pub fn sent_folder(folders: &[Folder]) -> Option<&Folder> {
    folders
        .iter()
        .find(|folder| folder.selectable && folder.sent)
        .or_else(|| {
            folders
                .iter()
                .find(|folder| folder.selectable && folder.name == "Đã gửi")
        })
}

pub fn archive_sent<T: std::io::Read + std::io::Write>(
    session: &mut imap::Session<T>,
    folders: &[Folder],
    raw: &[u8],
) -> Result<String> {
    let destination = if let Some(folder) = sent_folder(folders) {
        folder.path.clone()
    } else {
        session.create("Sent")?;
        "Sent".into()
    };
    if destination.chars().any(char::is_control) {
        bail!("Tên thư mục Đã gửi không hợp lệ");
    }
    let parsed = mailparse::parse_mail(raw)?;
    let id = parsed
        .headers
        .get_first_value("Message-ID")
        .context("Thiếu Message-ID để lưu thư đã gửi")?;
    if id.chars().any(char::is_control) {
        bail!("Message-ID không hợp lệ");
    }
    session.select(&destination)?;
    let escaped_id = id.replace('\\', "\\\\").replace('"', "\\\"");
    // Servers such as Gmail may already save SMTP submissions. Also makes retrying
    // an APPEND whose response was lost safe without re-sending the email.
    if session
        .uid_search(format!("HEADER Message-ID \"{escaped_id}\""))?
        .is_empty()
    {
        let escaped = destination.replace('\\', "\\\\").replace('"', "\\\"");
        session.append_with_flags(escaped, raw, &[Flag::Seen])?;
    }
    Ok(destination)
}

#[cfg(test)]
#[path = "mail_protocol_tests.rs"]
mod protocol_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf8_body_with_missing_or_wrong_western_charset_renders_vietnamese() {
        for header in [
            "Content-Type: text/plain",
            "Content-Type: text/plain; charset=iso-8859-1",
            "Content-Type: text/plain; charset=windows-1252",
        ] {
            let raw = format!("{header}\r\n\r\nCái mail");
            assert_eq!(parse_body(1, raw.as_bytes()).unwrap().text, "Cái mail");
        }
        let raw = b"Content-Type: text/plain; charset=iso-8859-1\r\n\r\nCaf\xe9";
        assert_eq!(parse_body(1, raw).unwrap().text, "Café");
        let raw = "Content-Type: text/html; charset=iso-8859-1\r\n\r\n<p>Cái mail</p>";
        let body = parse_body(1, raw.as_bytes()).unwrap();
        assert!(body.html.unwrap().contains("Cái mail"));
        assert!(body.text.contains("Cái mail"));
    }

    #[test]
    fn base64_utf8_and_decomposed_vietnamese_are_decoded_before_display() {
        use base64::Engine;
        use unicode_normalization::UnicodeNormalization;
        let text: String = "Cái mail — Nguyễn".nfd().collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let raw = format!("Content-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: base64\r\n\r\n{encoded}");
        assert_eq!(
            parse_body(1, raw.as_bytes()).unwrap().text,
            "Cái mail — Nguyễn"
        );
    }

    #[test]
    fn notification_excerpt_ignores_attachment_text_and_limits_length() {
        let raw = format!("Content-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=secret.txt\r\n\r\nSECRET\r\n--x\r\nContent-Type: text/plain\r\n\r\n{}\r\n--x--\r\n", "Cái mail dài ".repeat(60));
        let preview = preview_from_raw(raw.as_bytes()).unwrap();
        assert!(!preview.contains("SECRET"));
        assert!(preview.starts_with("Cái mail dài"));
        assert!(preview.ends_with('…'));
        assert!(preview.chars().count() <= 221);
    }

    #[test]
    fn truncated_base64_and_utf8_prefixes_still_produce_readable_excerpts() {
        use base64::Engine;
        let text = "Cái mail dài — nội dung tiếng Việt. ".repeat(2000);
        let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        for raw in [format!("Content-Type: text/plain\r\n\r\n{text}"), format!("Content-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: base64\r\n\r\n{encoded}")] {
            let preview = preview_from_raw(&raw.as_bytes()[..16384]).unwrap();
            assert!(preview.starts_with("Cái mail dài — nội dung tiếng Việt."));
            assert!(preview.chars().count() <= 221);
        }
    }
    #[test]
    fn vietnamese_display_text_is_composed_without_changing_identifiers() {
        use unicode_normalization::UnicodeNormalization;
        let original = "Hộp thư đi — Nguyễn Công Lý";
        let decomposed: String = original.nfd().collect();
        assert_ne!(decomposed, original);
        assert_eq!(display_text(&decomposed), original);
        let raw =
            format!("From: {decomposed} <sender@example.com>\r\nSubject: {decomposed}\r\n\r\nBody");
        let body = parse_body(1, raw.as_bytes()).unwrap();
        assert_eq!(body.subject, original);
        assert!(body.from.starts_with(original));
    }

    #[test]
    fn attachment_names_cannot_escape_save_location_or_use_windows_device_names() {
        assert_eq!(attachment_filename("../../secret.xlsx"), "secret.xlsx");
        assert_eq!(attachment_filename("C:\\folder\\CON.txt"), "_CON.txt");
        assert_eq!(attachment_filename("NUL"), "_NUL");
        assert_eq!(attachment_filename(".."), "attachment.bin");
        assert_eq!(attachment_filename("report:2026?.csv"), "report_2026_.csv");
    }

    #[test]
    fn attachments_preserve_binary_bytes_and_duplicate_filenames() {
        let raw = concat!("MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n",
            "--x\r\nContent-Type: text/plain\r\n\r\nBody\r\n",
            "--x\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=data.bin\r\nContent-Transfer-Encoding: base64\r\n\r\nAAH+/w==\r\n",
            "--x\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=data.bin\r\nContent-ID: <picture>\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--x--\r\n");
        let body = parse_body(1, raw.as_bytes()).unwrap();
        assert_eq!(body.attachments.len(), 2);
        assert_eq!(body.attachments[0].data, [0, 1, 254, 255]);
        assert_eq!(body.attachments[1].data, b"hello");
        assert_eq!(body.attachments[0].name, body.attachments[1].name);
    }
    #[test]
    fn decodes_vietnamese_and_does_not_display_attachment_as_body() {
        let raw = concat!("From: sender@example.com\r\nSubject: =?UTF-8?B?WGluIGNow6Bv?=\r\n",
            "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n",
            "--x\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello\r\n",
            "--x\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=secret.txt\r\n\r\nSECRET\r\n--x--\r\n");
        let body = parse_body(42, raw.as_bytes()).unwrap();
        assert_eq!(body.subject, "Xin chào");
        assert!(body.text.contains("Hello"));
        assert!(!body.text.contains("SECRET"));
        assert_eq!(body.attachments[0].name, "secret.txt");
        assert_eq!(body.attachments[0].data, b"SECRET");
    }
    #[test]
    fn html_is_converted_to_text() {
        let body = parse_body(
            1,
            b"Content-Type: text/html\r\n\r\n<p>Hello <b>team</b></p>",
        )
        .unwrap();
        assert!(body.text.contains("team"));
        assert!(!body.text.contains("<p>"));
        assert!(body.html.as_ref().unwrap().contains("<b>team</b>"));
    }

    #[test]
    fn keeps_html_alternative_and_inline_cid_image_with_filename() {
        let raw = concat!("MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n",
            "--x\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nPlain fallback\r\n",
            "--x\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p style=\"color:red\">Formatted</p><img src=\"cid:logo\">\r\n",
            "--x\r\nContent-Type: image/png; name=logo.png\r\nContent-Disposition: inline; filename=logo.png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--x--\r\n");
        let body = parse_body(1, raw.as_bytes()).unwrap();
        assert!(body.text.contains("Plain fallback"));
        let html = body.html.unwrap();
        assert!(html.contains("color:red"));
        assert!(html.contains("data:image/png;base64,aGVsbG8="));
        assert!(!html.contains("cid:logo"));
        assert!(body.attachments.is_empty());
    }
}
