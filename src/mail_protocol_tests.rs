//! Protocol tests use only a loopback fake server, never a configured account.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

struct FakeServer {
    session: imap::Session<TcpStream>,
    commands: Arc<Mutex<Vec<String>>>,
    server: thread::JoinHandle<()>,
}

fn fake_server(unseen: &[u32]) -> FakeServer {
    fake_server_with_capabilities(unseen, "IMAP4rev1 MOVE UIDPLUS")
}

fn fake_server_with_capabilities(unseen: &[u32], capabilities: &str) -> FakeServer {
    let capabilities = capabilities.to_string();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let unseen = unseen
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let commands = Arc::new(Mutex::new(Vec::new()));
    let received = commands.clone();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut input = BufReader::new(socket.try_clone().unwrap());
        socket.write_all(b"* OK test server\r\n").unwrap();
        loop {
            let mut line = String::new();
            match input.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let (tag, command) = line.trim_end().split_once(' ').unwrap();
            received.lock().unwrap().push(command.into());
            let data = if command.starts_with("LOGIN ") {
                String::new()
            } else if command.starts_with("SELECT ") {
                "* FLAGS (\\Seen)\r\n* 501 EXISTS\r\n* OK [UIDVALIDITY 77] valid\r\n* OK [UIDNEXT 80001] next\r\n".into()
            } else if command == "UID SEARCH UNSEEN" {
                if unseen.is_empty() {
                    "* SEARCH\r\n".into()
                } else {
                    format!("* SEARCH {unseen}\r\n")
                }
            } else if command == "CAPABILITY" {
                format!("* CAPABILITY {capabilities}\r\n")
            } else if command.starts_with("UID STORE ")
                || command.starts_with("UID MOVE ")
                || command.starts_with("UID COPY ")
                || command.starts_with("UID EXPUNGE ")
            {
                String::new()
            } else if command.starts_with("LIST ") {
                "* LIST () \"/\" \"inbox\"\r\n* LIST (\\Noselect) \"/\" \"Projects\"\r\n* LIST (\\Sent) \"/\" \"Sent Items\"\r\n* LIST () \"/\" \"Projects/&ZeVnLIqe-\"\r\n* LIST (\\Trash) \".\" \"INBOX.Deleted\"\r\n* LIST () \".\" \"Dept.Team.Reports\"\r\n* LIST () NIL \"Flat/Name\"\r\n".into()
            } else {
                socket
                    .write_all(format!("{tag} BAD unsupported\r\n").as_bytes())
                    .unwrap();
                continue;
            };
            socket
                .write_all(format!("{data}{tag} OK completed\r\n").as_bytes())
                .unwrap();
        }
    });
    let socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut client = imap::Client::new(socket);
    client.read_greeting().unwrap();
    let session = client
        .login("test-user", "test-password")
        .map_err(|(error, _)| error)
        .unwrap();
    FakeServer {
        session,
        commands,
        server,
    }
}

#[test]
fn bulk_all_uses_server_unseen_uids_in_the_selected_folder() {
    let mut fake = fake_server(&[50000, 5, 9001]);
    let count = mark_read(&mut fake.session, "Projects/&ZeVnLIqe-", 77, None).unwrap();
    assert_eq!(count, 3);
    drop(fake.session);
    fake.server.join().unwrap();
    let commands = fake.commands.lock().unwrap();
    assert!(commands.contains(&"SELECT \"Projects/&ZeVnLIqe-\"".into()));
    assert!(commands.contains(&"UID STORE 5,9001,50000 +FLAGS.SILENT (\\Seen)".into()));
    assert!(!commands
        .iter()
        .any(|command| command.contains("INBOX") || command.contains("EXPUNGE")));
}

#[test]
fn bulk_selection_deduplicates_uids_without_marking_other_mail() {
    let mut fake = fake_server(&[100, 101, 102]);
    assert_eq!(
        mark_read(&mut fake.session, "Sent Items", 77, Some(&[0, 901, 7, 901])).unwrap(),
        2
    );
    drop(fake.session);
    fake.server.join().unwrap();
    let commands = fake.commands.lock().unwrap();
    assert!(commands.contains(&"UID STORE 7,901 +FLAGS.SILENT (\\Seen)".into()));
    assert!(!commands
        .iter()
        .any(|command| command.starts_with("UID SEARCH")));
}

#[test]
fn changed_uid_validity_prevents_any_flag_write() {
    let mut fake = fake_server(&[123]);
    assert!(mark_read(&mut fake.session, "INBOX", 78, None).is_err());
    drop(fake.session);
    fake.server.join().unwrap();
    assert!(!fake
        .commands
        .lock()
        .unwrap()
        .iter()
        .any(|command| command.starts_with("UID STORE")));
}

#[test]
fn empty_folder_never_sends_a_wildcard_store() {
    let mut fake = fake_server(&[]);
    assert_eq!(mark_read(&mut fake.session, "INBOX", 77, None).unwrap(), 0);
    drop(fake.session);
    fake.server.join().unwrap();
    assert!(!fake
        .commands
        .lock()
        .unwrap()
        .iter()
        .any(|command| command.starts_with("UID STORE")));
}

#[test]
fn server_folders_preserve_wire_names_and_respect_noselect() {
    let mut fake = fake_server(&[]);
    let found = folders(&mut fake.session).unwrap();
    drop(fake.session);
    fake.server.join().unwrap();
    assert_eq!(found[0], Folder::inbox());
    assert!(
        !found
            .iter()
            .find(|f| f.path == "Projects")
            .unwrap()
            .selectable
    );
    assert_eq!(
        found.iter().find(|f| f.path == "Sent Items").unwrap().name,
        "Đã gửi"
    );
    let japanese = found
        .iter()
        .find(|f| f.path == "Projects/&ZeVnLIqe-")
        .unwrap();
    assert_eq!(japanese.name, "日本語");
    assert_eq!(japanese.depth, 1);
}

#[test]
fn modified_utf7_handles_vietnamese_ampersands_and_malformed_names() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let original = "Dự án tháng 12";
    let bytes = original
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    let encoded = format!(
        "&{}-",
        STANDARD
            .encode(bytes)
            .trim_end_matches('=')
            .replace('/', ",")
    );
    assert_eq!(decode_folder_name(&encoded), original);
    assert_eq!(decode_folder_name("R&-D"), "R&D");
    assert_eq!(decode_folder_name("Broken&zzz"), "Broken&zzz");
}

#[test]
fn tree_uses_wire_delimiters_and_synthesizes_missing_ancestors() {
    let mut fake = fake_server(&[]);
    let found = folders(&mut fake.session).unwrap();
    drop(fake.session);
    fake.server.join().unwrap();
    let get = |path: &str| found.iter().find(|f| f.path == path).unwrap();
    assert_eq!(
        get("Dept.Team.Reports").parent.as_deref(),
        Some("Dept.Team")
    );
    assert_eq!(get("Dept.Team").parent.as_deref(), Some("Dept"));
    assert!(!get("Dept").selectable);
    assert_eq!(get("Flat/Name").parent, None);
    assert!(get("INBOX.Deleted").trash);
    assert_eq!(get("INBOX.Deleted").parent.as_deref(), Some("INBOX"));
}

#[test]
fn delete_moves_only_selected_uids_and_keeps_other_deleted_mail() {
    let mut fake = fake_server(&[]);
    assert_eq!(
        delete(
            &mut fake.session,
            "INBOX",
            77,
            &[0, 9, 7, 9],
            Some("INBOX.Deleted")
        )
        .unwrap(),
        2
    );
    drop(fake.session);
    fake.server.join().unwrap();
    let commands = fake.commands.lock().unwrap();
    assert!(commands.contains(&"UID MOVE 7,9 \"INBOX.Deleted\"".into()));
    assert!(!commands
        .iter()
        .any(|c| c.contains("EXPUNGE") || c.starts_with("UID STORE") || c.starts_with("UID COPY")));
}

#[test]
fn delete_fallback_copies_before_removing_only_selected_uids() {
    let mut fake = fake_server_with_capabilities(&[], "IMAP4rev1 UIDPLUS");
    delete(
        &mut fake.session,
        "Projects",
        77,
        &[12],
        Some("Deleted Items"),
    )
    .unwrap();
    drop(fake.session);
    fake.server.join().unwrap();
    let commands = fake.commands.lock().unwrap();
    let copy = commands
        .iter()
        .position(|c| c == "UID COPY 12 \"Deleted Items\"")
        .unwrap();
    let flag = commands
        .iter()
        .position(|c| c == "UID STORE 12 +FLAGS.SILENT (\\Deleted)")
        .unwrap();
    let expunge = commands.iter().position(|c| c == "UID EXPUNGE 12").unwrap();
    assert!(copy < flag && flag < expunge);
    assert!(!commands.iter().any(|c| c == "EXPUNGE"));
}

#[test]
fn permanent_delete_never_expunges_other_uids() {
    let mut fake = fake_server(&[]);
    delete(&mut fake.session, "INBOX.Deleted", 77, &[99], None).unwrap();
    drop(fake.session);
    fake.server.join().unwrap();
    let commands = fake.commands.lock().unwrap();
    assert!(commands.contains(&"UID EXPUNGE 99".into()));
    assert!(!commands
        .iter()
        .any(|c| c == "EXPUNGE" || c.starts_with("UID COPY") || c.starts_with("UID MOVE")));
}

#[test]
fn delete_refuses_unsafe_servers_and_changed_mailboxes_without_writes() {
    for (capabilities, validity, trash) in [
        ("IMAP4rev1", 77, Some("Trash")),
        ("IMAP4rev1 MOVE", 77, None),
        ("IMAP4rev1 MOVE UIDPLUS", 78, Some("Trash")),
    ] {
        let mut fake = fake_server_with_capabilities(&[], capabilities);
        assert!(delete(&mut fake.session, "INBOX", validity, &[1], trash).is_err());
        drop(fake.session);
        fake.server.join().unwrap();
        let commands = fake.commands.lock().unwrap();
        assert!(!commands.iter().any(|c| c.starts_with("UID STORE")
            || c.starts_with("UID MOVE")
            || c.starts_with("UID COPY")
            || c.contains("EXPUNGE")));
    }
}

#[test]
fn empty_delete_never_sends_a_wildcard_or_mutation() {
    let mut fake = fake_server(&[]);
    assert_eq!(
        delete(&mut fake.session, "INBOX", 77, &[0], Some("Trash")).unwrap(),
        0
    );
    drop(fake.session);
    fake.server.join().unwrap();
    assert_eq!(fake.commands.lock().unwrap().len(), 1); // LOGIN only
}
