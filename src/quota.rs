//! Read-only QUOTA query on an isolated TLS connection. imap 2.x cannot parse QUOTA
//! responses; keeping this separate also leaves the selected mail session intact.
use crate::{config::Settings, mail};
use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader, Read, Write};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StorageQuota {
    pub used: u64,
    pub limit: u64,
}

impl StorageQuota {
    pub fn remaining(self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    pub fn fraction(self) -> f32 {
        if self.limit == 0 {
            1.0
        } else {
            (self.used as f64 / self.limit as f64).clamp(0.0, 1.0) as f32
        }
    }

    pub fn summary(self) -> String {
        format!("Còn {} / {}", size(self.remaining()), size(self.limit))
    }

    pub fn detail(self) -> String {
        format!(
            "Đã dùng {} ({:.0}%) trên hạn mức {}",
            size(self.used),
            self.fraction() * 100.0,
            size(self.limit)
        )
    }
}

fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn fetch(settings: &Settings) -> Result<Option<StorageQuota>> {
    let stream = mail::connect_tls(settings)?;
    let password = settings.password()?;
    query(stream, settings.login(), password.as_str())
}

fn quoted(value: &str) -> Result<String> {
    if value.chars().any(char::is_control) {
        bail!("Thông tin đăng nhập IMAP không hợp lệ");
    }
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn line<R: BufRead>(reader: &mut R) -> Result<String> {
    let mut bytes = Vec::new();
    // Bound each response line and the total response; never allocate from a server literal size.
    (&mut *reader).take(65_537).read_until(b'\n', &mut bytes)?;
    if bytes.len() > 65_536 || !bytes.ends_with(b"\r\n") {
        bail!("Phản hồi dung lượng IMAP không hợp lệ");
    }
    String::from_utf8(bytes).context("Phản hồi dung lượng IMAP không hợp lệ")
}

fn command<T: Read + Write>(
    reader: &mut BufReader<T>,
    tag: &str,
    command: &str,
) -> Result<Vec<String>> {
    write!(reader.get_mut(), "{tag} {command}\r\n")?;
    reader.get_mut().flush()?;
    let mut lines = Vec::new();
    let mut total = 0;
    loop {
        let response = line(reader)?;
        total += response.len();
        if total > 1024 * 1024 {
            bail!("Phản hồi dung lượng IMAP quá lớn");
        }
        let mut words = response.split_ascii_whitespace();
        let first = words.next().unwrap_or_default();
        let status = words.next().unwrap_or_default();
        if first == tag {
            if status.eq_ignore_ascii_case("OK") {
                return Ok(lines);
            }
            bail!("Máy chủ từ chối truy vấn dung lượng");
        }
        if first == "+" || (first == "*" && status.eq_ignore_ascii_case("BYE")) {
            bail!("Máy chủ dừng truy vấn dung lượng");
        }
        lines.push(response);
    }
}

fn query<T: Read + Write>(
    stream: T,
    username: &str,
    password: &str,
) -> Result<Option<StorageQuota>> {
    let mut reader = BufReader::new(stream);
    let greeting = line(&mut reader)?;
    let status = greeting.split_ascii_whitespace().nth(1).unwrap_or_default();
    if status.eq_ignore_ascii_case("OK") {
        let login =
            zeroize::Zeroizing::new(format!("LOGIN {} {}", quoted(username)?, quoted(password)?));
        command(&mut reader, "Q1", login.as_str())
            .context("Không đăng nhập được để đọc dung lượng")?;
    } else if !status.eq_ignore_ascii_case("PREAUTH") {
        bail!("Máy chủ không sẵn sàng cung cấp dung lượng");
    }
    let capabilities = command(&mut reader, "Q2", "CAPABILITY")?;
    let supported = capabilities
        .iter()
        .filter(|line| line.to_ascii_uppercase().starts_with("* CAPABILITY "))
        .flat_map(|line| line.split_ascii_whitespace())
        .any(|item| {
            item.eq_ignore_ascii_case("QUOTA") || item.eq_ignore_ascii_case("QUOTA=RES-STORAGE")
        });
    if !supported {
        return Ok(None);
    }
    let lines = command(&mut reader, "Q3", "GETQUOTAROOT \"INBOX\"")?;
    parse(&lines)
}

fn parse(lines: &[String]) -> Result<Option<StorageQuota>> {
    let mut quotas = Vec::new();
    for line in lines
        .iter()
        .filter(|line| line.to_ascii_uppercase().starts_with("* QUOTA "))
    {
        // The root is an opaque quoted string or atom. Ignore parentheses inside its quotes.
        let mut quoted = false;
        let mut escaped = false;
        let mut start = None;
        for (at, byte) in line.bytes().enumerate() {
            if escaped {
                escaped = false;
                continue;
            }
            if quoted && byte == b'\\' {
                escaped = true;
                continue;
            }
            if byte == b'"' {
                quoted = !quoted;
            }
            if !quoted && byte == b'(' {
                start = Some(at + 1);
                break;
            }
        }
        let Some(start) = start else {
            bail!("Thiếu dữ liệu dung lượng IMAP");
        };
        let resources = line[start..]
            .trim()
            .strip_suffix(')')
            .context("Dữ liệu dung lượng IMAP không hợp lệ")?;
        let tokens: Vec<_> = resources.split_ascii_whitespace().collect();
        if !tokens.len().is_multiple_of(3) {
            bail!("Dữ liệu dung lượng IMAP không hợp lệ");
        }
        for resource in tokens
            .chunks(3)
            .filter(|resource| resource[0].eq_ignore_ascii_case("STORAGE"))
        {
            let bytes = |value: &str| -> Result<u64> {
                value
                    .parse::<u64>()?
                    .checked_mul(1024)
                    .context("Dung lượng IMAP vượt giới hạn")
            };
            quotas.push(StorageQuota {
                used: bytes(resource[1])?,
                limit: bytes(resource[2])?,
            });
        }
    }
    // Multiple roots can constrain the same mailbox. Show the tightest remaining allowance.
    Ok(quotas.into_iter().min_by_key(|quota| quota.remaining()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{TcpListener, TcpStream},
        thread,
    };

    #[test]
    fn missing_quota_capability_is_reported_without_requesting_storage() {
        struct Dialogue {
            input: std::io::Cursor<Vec<u8>>,
            output: std::rc::Rc<std::cell::RefCell<Vec<u8>>>,
        }
        impl Read for Dialogue {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.input.read(buf)
            }
        }
        impl Write for Dialogue {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.output.borrow_mut().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let output = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let stream = Dialogue {
            input: std::io::Cursor::new(
                b"* PREAUTH ready\r\n* CAPABILITY IMAP4rev1\r\nQ2 OK capability\r\n".to_vec(),
            ),
            output: output.clone(),
        };
        assert_eq!(query(stream, "user", "pass").unwrap(), None);
        assert_eq!(output.borrow().as_slice(), b"Q2 CAPABILITY\r\n");
    }

    #[test]
    fn quota_query_is_read_only_and_handles_shared_roots() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            reader.get_mut().write_all(b"* OK fake server\r\n").unwrap();
            for (expected, response) in [
                ("Q1 LOGIN \"user\" \"pass\"", "Q1 OK logged in\r\n"),
                ("Q2 CAPABILITY", "* CAPABILITY IMAP4rev1 QUOTA\r\nQ2 OK capabilities\r\n"),
                ("Q3 GETQUOTAROOT \"INBOX\"", "* QUOTAROOT INBOX \"\"\r\n* QUOTA \"\" (MESSAGE 10 100 STORAGE 470733 716800)\r\nQ3 OK quota\r\n"),
            ] {
                let mut received = String::new();
                reader.read_line(&mut received).unwrap();
                assert_eq!(received.trim(), expected);
                reader.get_mut().write_all(response.as_bytes()).unwrap();
            }
        });
        let quota = query(TcpStream::connect(address).unwrap(), "user", "pass")
            .unwrap()
            .unwrap();
        server.join().unwrap();
        assert_eq!(quota.limit, 700 * 1024 * 1024);
        assert!(quota.detail().contains("459.7 MB (66%)"));
        assert!(quota.summary().contains("240.3 MB"));
    }

    #[test]
    fn quota_parsing_handles_exhaustion_multiple_roots_and_invalid_numbers() {
        let parse_line = |value: &str| parse(&[value.into()]);
        assert_eq!(
            parse_line("* QUOTA \"root (shared)\" (STORAGE 100 80)")
                .unwrap()
                .unwrap()
                .remaining(),
            0
        );
        assert_eq!(parse_line("* QUOTA x (MESSAGE 1 10)").unwrap(), None);
        assert!(parse_line("* QUOTA x (STORAGE 1 bad)").is_err());
        assert!(parse_line("* QUOTA x (STORAGE 1 18446744073709551615)").is_err());
        let quota = parse(&[
            "* QUOTA user (STORAGE 10 100)".into(),
            "* QUOTA shared (STORAGE 40 60)".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(quota.remaining(), 20 * 1024);
        assert_eq!(StorageQuota { used: 1, limit: 0 }.fraction(), 1.0);
        assert!(quoted("bad\r\nname").is_err());
    }
}
