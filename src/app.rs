use crate::{
    config::Settings,
    html_mail,
    mail::{Attachment, Body, Draft, Folder, Header, Snapshot},
    notifications::{MailNotice, MessageTarget, NoticeAction, Notifications},
    platform, startup,
    ui::{self, *},
    updater,
    worker::{self, Command, Event, NewMailTracker},
};
use eframe::egui::{self, Color32, RichText};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc::{Receiver, Sender},
    time::{Duration, SystemTime},
};
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq)]
enum SettingsTab {
    Account,
    Application,
}

#[derive(Clone, Default)]
struct DragMail {
    folder: String,
    view: u64,
    validity: u32,
    uids: Vec<u32>,
}

#[cfg(test)]
mod interaction_tests {
    use super::*;

    fn drag_to_folder(
        uids: Vec<u32>,
        selectable: bool,
        trash: bool,
        active: bool,
    ) -> Option<(DragMail, String)> {
        let ctx = egui::Context::default();
        ui::setup(&ctx);
        let header = Header {
            uid: 12,
            from: "Preview".into(),
            subject: "Synthetic mail".into(),
            date: String::new(),
            unread: true,
        };
        let target = Folder {
            path: "Projects/2026".into(),
            name: "2026".into(),
            depth: 0,
            parent: None,
            selectable,
            trash,
            sent: false,
        };
        let mut source_rect = egui::Rect::NOTHING;
        let mut target_rect = egui::Rect::NOTHING;
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 500.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response = mail_row(ui, &header, false, true);
                    source_rect = response.rect;
                    if response.drag_started() {
                        response.dnd_set_drag_payload(DragMail {
                            folder: "INBOX".into(),
                            view: 7,
                            validity: 77,
                            uids: uids.clone(),
                        });
                    }
                    let before = ui.cursor().min;
                    folder_item(
                        ui,
                        &target,
                        if active { &target.path } else { "INBOX" },
                        0,
                        true,
                    );
                    target_rect =
                        egui::Rect::from_min_size(before, egui::vec2(ui.available_width(), 32.0));
                });
            });
            (source_rect.center(), target_rect.center())
        };
        let (source, destination) = frame(vec![]);
        frame(vec![egui::Event::PointerMoved(source)]);
        frame(vec![egui::Event::PointerButton {
            pos: source,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        frame(vec![egui::Event::PointerMoved(
            source + egui::vec2(20.0, 0.0),
        )]);
        frame(vec![egui::Event::PointerMoved(destination)]);
        frame(vec![egui::Event::PointerButton {
            pos: destination,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        ctx.data_mut(|data| data.remove_temp(egui::Id::new("mail-move-drop")))
    }

    #[test]
    fn single_and_group_drags_retain_source_mailbox_identity() {
        for uids in [vec![12], vec![12, 99]] {
            let (payload, destination) =
                drag_to_folder(uids.clone(), true, false, false).expect("valid label drop");
            assert_eq!(payload.folder, "INBOX");
            assert_eq!(payload.view, 7);
            assert_eq!(payload.validity, 77);
            assert_eq!(payload.uids, uids);
            assert_eq!(destination, "Projects/2026");
        }
    }

    #[test]
    fn label_drop_rejects_trash_current_folder_and_nonselectable_parents() {
        for (selectable, trash, active) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            assert!(drag_to_folder(vec![12], selectable, trash, active).is_none());
        }
    }

    fn preview_app() -> MailApp {
        MailApp::with_mode(
            &eframe::CreationContext::_new_kittest(egui::Context::default()),
            true,
        )
    }

    #[test]
    fn moved_mail_disappears_from_source_and_cache_across_navigation() {
        let mut app = preview_app();
        app.selected = Some(105);
        app.selected_uids.extend([104, 105]);
        app.command(Command::Move {
            folder: "INBOX".into(),
            view: 0,
            validity: 1,
            uids: vec![104, 105],
            destination: "Projects/2026".into(),
        });
        assert_eq!(app.snapshot.as_ref().unwrap().total, 3);
        assert_eq!(app.inbox_unread, 0);
        assert!(app.selected.is_none() && app.selected_uids.is_empty());
        assert_eq!(app.folder_cache["INBOX"].total, 3);
        app.select_folder("Projects/2026".into());
        let target = app.snapshot.as_ref().unwrap();
        assert_eq!(target.total, 2);
        assert_eq!(target.unread, 2);
        app.select_folder("INBOX".into());
        assert_eq!(app.snapshot.as_ref().unwrap().total, 3);
        assert!(!app
            .snapshot
            .as_ref()
            .unwrap()
            .headers
            .iter()
            .any(|header| [104, 105].contains(&header.uid)));
    }

    #[test]
    fn confirmed_move_stays_removed_when_subsequent_refresh_fails() {
        let mut app = preview_app();
        let (events, receiver) = std::sync::mpsc::channel();
        app.rx = receiver;
        app.selected = Some(105);
        app.busy = true;
        events
            .send(Event::Moved(
                app.revision,
                app.view_epoch,
                vec![105],
                "Projects".into(),
            ))
            .unwrap();
        events
            .send(Event::Error(
                app.revision,
                app.view_epoch,
                "Synthetic refresh failure".into(),
            ))
            .unwrap();
        app.receive();
        assert!(!app.busy);
        assert!(app.error.is_some());
        assert!(app.selected.is_none());
        assert!(!app.folder_cache["INBOX"]
            .headers
            .iter()
            .any(|header| header.uid == 105));
    }

    #[test]
    fn late_body_cannot_replace_the_latest_selection() {
        let mut app = preview_app();
        app.open_message(105, 1);
        let old = app.body.take().unwrap();
        app.open_message(104, 1);
        assert!(app.body.is_some());
        app.busy = true;
        app.open_message(105, 1);
        app.open_message(103, 1);
        assert!(app.body.is_none());
        let (tx, rx) = std::sync::mpsc::channel();
        app.rx = rx;
        app.busy = false;
        app.start_pending_read();
        tx.send(Event::Body(app.revision, app.view_epoch, old))
            .unwrap();
        app.receive();
        assert_eq!(app.body.as_ref().unwrap().uid, 103);
    }

    #[test]
    fn preview_tray_update_preserves_edits_and_skips_network() {
        let mut app = preview_app();
        let ctx = egui::Context::default();
        app.draft.subject = "Unsent".into();
        app.check_update_from_tray(&ctx);
        assert!(app.settings_open && app.settings_tab == SettingsTab::Application);
        app.edit.display_name = "Unsaved".into();
        app.check_update_from_tray(&ctx);
        assert_eq!(app.edit.display_name, "Unsaved");
        assert_eq!(app.draft.subject, "Unsent");
        assert!(!app.updater.busy && !app.updater.ready());
    }

    #[test]
    fn folder_sidebar_drags_closed_and_open() {
        let mut app = preview_app();
        let ctx = egui::Context::default();
        ui::setup(&ctx);
        let mut frame = |events| {
            let mut width = 0.0;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 760.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    app.sidebar(ctx, false);
                    width = ctx.available_rect().left();
                },
            );
            width
        };
        let mut width = frame(vec![]);
        for (end, expected) in [(110.0, 72.0), (240.0, 240.0)] {
            let start = egui::pos2(width, 250.0);
            let finish = egui::pos2(end, 250.0);
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(start)]);
            frame(vec![button(start, true)]);
            frame(vec![egui::Event::PointerMoved(finish)]);
            frame(vec![]);
            frame(vec![button(finish, false)]);
            width = frame(vec![]);
            assert!((width - expected).abs() < 2.0, "sidebar width {width}");
        }
        // Toggle repeatedly after resizing and leave the pointer stationary.
        for scale in [1.0, 1.25, 1.5] {
            ctx.set_pixels_per_point(scale);
            frame(vec![]);
            for (x, expected) in [(205.0, 72.0), (36.0, 240.0)] {
                let pos = egui::pos2(x, 32.0);
                frame(vec![egui::Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    frame(vec![egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    }]);
                }
                for _ in 0..20 {
                    width = frame(vec![]);
                    assert!(
                        (width - expected).abs() < 1.0,
                        "scale {scale}, width {width}"
                    );
                }
            }
        }
    }

    #[test]
    fn compact_sidebar_displays_remaining_quota_inside_viewport() {
        let mut app = preview_app();
        let ctx = egui::Context::default();
        ui::setup(&ctx);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(780.0, 540.0),
                )),
                ..Default::default()
            },
            |ctx| {
                app.sidebar(ctx, true);
            },
        );
        let quota_text = output
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::epaint::Shape::Text(text) = &shape.shape {
                    if text.galley.job.text.contains("Còn 240.3 MB") {
                        return Some(text);
                    }
                }
                None
            })
            .expect("visible quota summary");
        assert!(quota_text.pos.y >= 0.0 && quota_text.pos.y + quota_text.galley.size().y <= 540.0);
    }

    #[test]
    fn clicking_notification_opens_matching_inbox_mail_and_keeps_draft() {
        let mut app = preview_app();
        app.select_folder("Sent".into());
        app.compose_open = true;
        app.draft.subject = "Unsent draft".into();
        app.notification_target = Some(Some(MessageTarget {
            uid: 105,
            validity: 1,
        }));
        app.follow_notification();
        assert_eq!(app.folder, "INBOX");
        assert_eq!(app.selected, Some(105));
        assert!(app.body.is_some());
        assert!(app.compose_open);
        assert_eq!(app.draft.subject, "Unsent draft");
    }

    #[test]
    fn stale_notification_cannot_open_reused_uid_and_busy_work_is_not_interrupted() {
        let mut app = preview_app();
        app.notification_target = Some(Some(MessageTarget {
            uid: 105,
            validity: 999,
        }));
        app.busy = true;
        app.follow_notification();
        assert!(app.notification_target.is_some());
        app.busy = false;
        app.follow_notification();
        assert!(app.notification_target.is_none());
        assert!(app.body.is_none() && app.selected.is_none());
        assert_eq!(app.snapshot.as_ref().unwrap().unread, 2);
    }

    #[test]
    fn clicking_attachment_name_downloads_a_unique_preview_copy_for_opening() {
        let ctx = egui::Context::default();
        let mut app = MailApp::with_mode(&eframe::CreationContext::_new_kittest(ctx.clone()), true);
        app.open_message(105, 1);
        let mut render = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180.0, 760.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.reader(ctx, false),
            )
        };
        let output = render(vec![]);
        let point = output
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::epaint::Shape::Text(text) = &shape.shape {
                    if text.galley.job.text == "Ke-hoach.csv" {
                        return Some(text.pos + text.galley.size() * 0.5);
                    }
                }
                None
            })
            .expect("attachment filename is clickable");
        render(vec![egui::Event::PointerMoved(point)]);
        render(vec![egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        render(vec![egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(app.save_attachment, Some((0, true)));
        app.download_attachment(&ctx, &eframe::Frame::_new_kittest());
        let (path, open) = app
            .download_result
            .take()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert!(open);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            app.body.as_ref().unwrap().attachments[0].data
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn compose_ui_shows_recipients_and_keeps_send_inside_compact_viewport() {
        for size in [egui::vec2(1196.0, 799.0), egui::vec2(820.0, 600.0)] {
            let mut app = preview_app();
            app.compose_open = true;
            app.draft.attachments.push(Attachment {
                name: "report.bin".into(),
                data: vec![0, 255],
            });
            let ctx = egui::Context::default();
            ui::setup(&ctx);
            let frame = eframe::Frame::_new_kittest();
            let input = || egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            // Let egui measure and position the window before inspecting its final paint.
            for _ in 0..3 {
                let _ = ctx.run(input(), |ctx| app.compose_window(ctx, &frame));
            }
            let output = ctx.run(input(), |ctx| app.compose_window(ctx, &frame));
            for label in ["Cc — Bản sao", "Bcc — Bản sao ẩn", "Gửi thư"] {
                let text = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::epaint::Shape::Text(text) if text.galley.job.text == label => {
                            Some(text)
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing compose label: {label}"));
                assert!(
                    text.pos.y >= 0.0 && text.pos.y + text.galley.size().y <= size.y,
                    "{label} is outside {size:?}"
                );
                assert!(text.pos.x >= 0.0 && text.pos.x + text.galley.size().x <= size.x);
            }
            assert_eq!(app.draft.attachments[0].data, vec![0, 255]);
        }
    }

    #[test]
    fn failed_send_preserves_all_recipients_and_attachment_bytes() {
        let mut app = preview_app();
        app.compose_open = true;
        app.busy = true;
        app.draft = Draft {
            to: "to@example.com".into(),
            cc: "copy@example.com".into(),
            bcc: "hidden@example.com".into(),
            text: "Synthetic draft".into(),
            attachments: vec![Attachment {
                name: "file.bin".into(),
                data: vec![0, 255],
            }],
            ..Default::default()
        };
        let (events, receiver) = std::sync::mpsc::channel();
        app.rx = receiver;
        events
            .send(Event::Error(
                app.revision,
                app.view_epoch,
                "Fake SMTP failure".into(),
            ))
            .unwrap();
        app.receive();
        assert!(app.compose_open);
        assert!(!app.busy);
        assert_eq!(app.draft.to, "to@example.com");
        assert_eq!(app.draft.cc, "copy@example.com");
        assert_eq!(app.draft.bcc, "hidden@example.com");
        assert_eq!(app.draft.text, "Synthetic draft");
        assert_eq!(app.draft.attachments[0].data, vec![0, 255]);
        events.send(Event::Sent(app.revision)).unwrap();
        app.receive();
        assert!(app.draft.is_empty());
    }

    #[test]
    fn delivered_mail_is_not_left_in_compose_when_only_sent_archival_fails() {
        let mut app = preview_app();
        app.compose_open = true;
        app.draft.subject = "Synthetic sent message".into();
        let (events, receiver) = std::sync::mpsc::channel();
        app.rx = receiver;
        events.send(Event::Sent(app.revision)).unwrap();
        events
            .send(Event::SentStored(
                app.revision,
                Some("Fake IMAP outage".into()),
            ))
            .unwrap();
        app.receive();
        assert!(!app.compose_open);
        assert!(app.draft.subject.is_empty());
        assert!(app.error.as_ref().unwrap().contains("không gửi lại"));
    }
}

pub struct MailApp {
    updater: updater::Updater,
    update_token: String,
    settings: Option<Settings>,
    edit: Settings,
    password: String,
    settings_open: bool,
    settings_tab: SettingsTab,
    settings_focus: bool,
    settings_opener: Option<egui::Id>,
    settings_error: Option<String>,
    settings_notice: Option<String>,
    startup_enabled: bool,
    startup_error: Option<String>,
    tx: Sender<Command>,
    rx: Receiver<Event>,
    revision: u64,
    snapshot: Option<Snapshot>,
    folder_cache: BTreeMap<String, Snapshot>,
    tracker: NewMailTracker,
    notifications: Notifications,
    notification_target: Option<Option<MessageTarget>>,
    announced_update: Option<String>,
    body: Option<Body>,
    selected: Option<u32>,
    busy: bool,
    pending_read: Option<MessageTarget>,
    error: Option<String>,
    status: String,
    shell: Option<platform::Shell>,
    shell_attempted: bool,
    shell_error: Option<String>,
    background_pending: bool,
    exiting: bool,
    query: String,
    unread_only: bool,
    compose_open: bool,
    draft: Draft,
    last_sync: Option<SystemTime>,
    preview: bool,
    preview_trash: Vec<Header>,
    preview_removed: BTreeSet<u32>,
    folder: String,
    folders: Vec<Folder>,
    view_epoch: u64,
    selected_uids: BTreeSet<u32>,
    inbox_unread: usize,
    quota: Option<crate::quota::StorageQuota>,
    quota_notice: String,
    viewer: html_mail::Viewer,
    html_rect: Option<egui::Rect>,
    formatted: bool,
    remote_images: bool,
    readable_font: bool,
    save_attachment: Option<(usize, bool)>,
    download_result: Option<Receiver<Result<(std::path::PathBuf, bool), String>>>,
    delete_confirmation: Option<Command>,
    sidebar_width: Option<f32>,
    sidebar_collapsed: bool,
    focus_updates: bool,
    logo: egui::TextureHandle,
}

impl MailApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::with_mode(cc, std::env::args().any(|a| a.starts_with("--preview")))
    }

    fn with_mode(cc: &eframe::CreationContext<'_>, preview: bool) -> Self {
        ui::setup(&cc.egui_ctx);
        let logo = cc.egui_ctx.load_texture(
            "rgmail-logo",
            egui::ColorImage::from_rgba_unmultiplied([96, 96], &crate::branding::rgba(96)),
            egui::TextureOptions::LINEAR,
        );
        let (tx, rx) = worker::start(cc.egui_ctx.clone());
        let (settings, error) = if preview {
            (
                Some(Settings {
                    email: "hello@example.com".into(),
                    display_name: "Minh Anh".into(),
                    imap_host: "mail.example.com".into(),
                    ..Settings::default()
                }),
                None,
            )
        } else {
            match Settings::load() {
                Ok(s) => (s, None),
                Err(e) => (None, Some(format!("{e:#}"))),
            }
        };
        if !preview {
            if let Some(config) = &settings {
                let _ = tx.send(Command::Configure(1, config.clone(), "INBOX".into(), 0));
            }
        }
        let startup_state = startup::is_enabled();
        let mut app = Self {
            updater: updater::Updater::default(),
            update_token: String::new(),
            edit: settings.clone().unwrap_or_default(),
            settings_open: settings.is_none(),
            settings_tab: SettingsTab::Account,
            settings_focus: true,
            settings_opener: None,
            settings_error: None,
            settings_notice: None,
            startup_enabled: startup_state.as_ref().copied().unwrap_or(false),
            startup_error: startup_state.err().map(|e| e.to_string()),
            pending_read: None,
            busy: settings.is_some() && !preview,
            background_pending: settings.is_some() && std::env::args().any(|a| a == "--background"),
            settings,
            password: String::new(),
            tx,
            rx,
            revision: 1,
            snapshot: None,
            folder_cache: BTreeMap::new(),
            tracker: NewMailTracker::default(),
            notifications: Notifications::default(),
            notification_target: None,
            announced_update: None,
            body: None,
            selected: None,
            error,
            status: if preview {
                "Bản xem trước · dữ liệu minh họa".into()
            } else {
                "Chưa kết nối".into()
            },
            shell: None,
            shell_attempted: false,
            shell_error: None,
            exiting: false,
            query: String::new(),
            unread_only: false,
            compose_open: false,
            draft: Draft::default(),
            last_sync: None,
            preview,
            preview_trash: Vec::new(),
            preview_removed: BTreeSet::new(),
            folder: "INBOX".into(),
            folders: vec![Folder::inbox()],
            view_epoch: 0,
            selected_uids: BTreeSet::new(),
            inbox_unread: 0,
            quota: None,
            quota_notice: "Đang kiểm tra dung lượng…".into(),
            viewer: html_mail::Viewer::default(),
            html_rect: None,
            formatted: true,
            remote_images: false,
            readable_font: true,
            save_attachment: None,
            download_result: None,
            delete_confirmation: None,
            sidebar_width: None,
            sidebar_collapsed: false,
            focus_updates: false,
            logo,
        };
        if preview {
            if std::env::args().any(|arg| arg == "--preview-notification") {
                app.notifications.push(MailNotice::new(
                    1,
                    "Mai Nguyễn",
                    "Kế hoạch cho tuần làm việc mới",
                    "hello@example.com",
                    Some(MessageTarget {
                        uid: 105,
                        validity: 1,
                    }),
                ).with_preview("Chào bạn, mình gửi kế hoạch tuần này. Nhờ bạn xem và phản hồi trước chiều nay nhé."));
            }
            app.quota = Some(crate::quota::StorageQuota {
                used: 470733 * 1024,
                limit: 700 * 1024 * 1024,
            });
            app.snapshot = Some(preview_snapshot());
            app.inbox_unread = 2;
            app.folders.extend(
                [
                    ("Sent", "Đã gửi"),
                    ("Drafts", "Thư nháp"),
                    ("Junk", "Thư rác"),
                    ("Trash", "Thùng rác"),
                    ("Projects", "Dự án"),
                    ("Projects/2026", "2026"),
                ]
                .map(|(path, name)| Folder {
                    path: path.into(),
                    name: name.into(),
                    depth: usize::from(path.contains('/')),
                    parent: path.rsplit_once('/').map(|(p, _)| p.to_string()),
                    selectable: true,
                    trash: path == "Trash",
                    sent: path == "Sent",
                }),
            );
            if std::env::args().any(|a| a == "--preview-empty") {
                let s = app.snapshot.as_mut().unwrap();
                s.headers.clear();
                s.total = 0;
                s.unread = 0;
                app.inbox_unread = 0;
            }
            if std::env::args().any(|a| a == "--preview-error") {
                app.error = Some("Không kết nối được máy chủ. Dữ liệu lần đồng bộ trước vẫn có thể xem; hãy kiểm tra mạng và thử lại.".into());
            }
        }
        if !preview {
            app.updater.recover_notice();
        }
        app
    }

    fn command(&mut self, command: Command) {
        if self.busy {
            return;
        }
        if self.preview {
            self.preview_command(command);
            return;
        }
        match self.tx.send(command) {
            Ok(()) => {
                self.busy = true;
                self.error = None;
                self.status = "Đang xử lý…".into();
            }
            Err(_) => {
                self.error = Some("Tiến trình đồng bộ đã dừng. Hãy khởi động lại RgMail.".into())
            }
        }
    }

    fn preview_command(&mut self, command: Command) {
        match command {
            Command::SelectFolder { folder, .. } => {
                let mut snapshot = preview_snapshot();
                snapshot.folder = folder.clone();
                if folder == "INBOX" {
                    snapshot
                        .headers
                        .retain(|h| !self.preview_removed.contains(&h.uid));
                } else {
                    snapshot.headers.clear();
                    snapshot.unread = 0;
                    snapshot.unseen_uids.clear();
                    if folder == "Sent" {
                        snapshot.headers.push(Header {
                            uid: 501,
                            from: "Minh Anh <hello@example.com>".into(),
                            subject: "Tài liệu cho cuộc họp ngày mai".into(),
                            date: "Wed, 02 Dec 2026 09:00:00 +0700".into(),
                            unread: false,
                        });
                    }
                    if folder == "Trash" {
                        snapshot.headers = self.preview_trash.clone();
                    }
                }
                snapshot.total = snapshot.headers.len() as u32;
                snapshot.unread = snapshot.headers.iter().filter(|h| h.unread).count();
                snapshot.unseen_uids = snapshot
                    .headers
                    .iter()
                    .filter(|h| h.unread)
                    .map(|h| h.uid)
                    .collect();
                self.snapshot = Some(self.folder_cache.get(&folder).cloned().unwrap_or(snapshot));
            }
            Command::Move {
                uids, destination, ..
            } => {
                if let Some(source) = &self.snapshot {
                    let target =
                        self.folder_cache
                            .entry(destination.clone())
                            .or_insert_with(|| Snapshot {
                                folder: destination.clone(),
                                headers: vec![],
                                unread: 0,
                                total: 0,
                                validity: 1,
                                next_uid: 1,
                                unseen_uids: vec![],
                            });
                    for header in source.headers.iter().filter(|h| uids.contains(&h.uid)) {
                        let mut copy = header.clone();
                        copy.uid = target.next_uid;
                        target.next_uid += 1;
                        if copy.unread {
                            target.unseen_uids.push(copy.uid);
                        }
                        target.headers.push(copy);
                    }
                    target.total = target.headers.len() as u32;
                    target.unread = target.unseen_uids.len();
                }
                if self.folder == "INBOX" {
                    self.preview_removed.extend(uids.iter().copied());
                }
                if self.folder == "Trash" {
                    self.preview_trash
                        .retain(|header| !uids.contains(&header.uid));
                }
                self.remove_messages(&uids);
                self.status = format!("Bản xem trước · đã chuyển {} thư", uids.len());
            }
            Command::Read { uid, .. } => {
                if let Some(h) = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.headers.iter().find(|h| h.uid == uid))
                {
                    self.body = Some(Body { uid, from: h.from.clone(), to: "hello@example.com".into(), subject: h.subject.clone(), date: h.date.clone(),
                        text: "Chào bạn,\n\nĐây là nội dung minh họa để kiểm tra giao diện RgMail. Không có kết nối tới máy chủ và không có email nào được gửi.\n\nThông tin chính được trình bày rõ ràng, có khoảng cách giữa các đoạn và dễ đọc trên nhiều kích thước cửa sổ.\n\nĐội ngũ RgMail".into(), html: Some(preview_html(&h.subject)), attachments: vec![Attachment { name: "Ke-hoach.csv".into(), data: "Công việc,Thời gian\r\nHọp nhóm,09:00\r\n".as_bytes().to_vec() }] });
                }
                self.preview_mark(&[uid], false);
            }
            Command::Delete { uids, trash, .. } => {
                if trash.is_some() {
                    if let Some(snapshot) = &self.snapshot {
                        self.preview_trash.extend(
                            snapshot
                                .headers
                                .iter()
                                .filter(|h| uids.contains(&h.uid))
                                .cloned(),
                        );
                    }
                    self.preview_removed.extend(uids.iter().copied());
                } else {
                    self.preview_trash.retain(|h| !uids.contains(&h.uid));
                }
                self.deleted(&uids, trash.is_none());
            }
            Command::Mark { uid, unread, .. } => self.preview_mark(&[uid], unread),
            Command::MarkRead { uids, .. } => {
                let uids = uids.unwrap_or_else(|| {
                    self.snapshot
                        .as_ref()
                        .map(|s| {
                            s.headers
                                .iter()
                                .filter(|h| h.unread)
                                .map(|h| h.uid)
                                .collect()
                        })
                        .unwrap_or_default()
                });
                self.preview_mark(&uids, false);
                self.selected_uids.clear();
                self.status = format!("Bản xem trước · đã đánh dấu {} thư là đã đọc", uids.len());
            }
            _ => {}
        }
    }

    fn preview_mark(&mut self, uids: &[u32], unread: bool) {
        if let Some(snapshot) = &mut self.snapshot {
            for header in &mut snapshot.headers {
                if uids.contains(&header.uid) {
                    header.unread = unread;
                }
            }
            snapshot.unread = snapshot.headers.iter().filter(|h| h.unread).count();
            if self.folder == "INBOX" {
                self.inbox_unread = snapshot.unread;
            }
        }
    }

    fn request_delete(&mut self, uids: Vec<u32>) {
        if self.busy || uids.is_empty() {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let in_trash = self
            .folders
            .iter()
            .any(|f| f.path == self.folder && f.trash);
        let trash = if in_trash {
            None
        } else {
            let Some(trash) = self.folders.iter().find(|f| f.trash && f.selectable) else {
                self.error = Some("Không tìm thấy Thùng rác trên máy chủ. Hãy đồng bộ lại danh sách thư mục hoặc kiểm tra trên webmail.".into());
                return;
            };
            Some(trash.path.clone())
        };
        let command = Command::Delete {
            folder: self.folder.clone(),
            view: self.view_epoch,
            validity: snapshot.validity,
            uids,
            trash,
        };
        if in_trash {
            self.delete_confirmation = Some(command);
        } else {
            self.command(command);
        }
    }

    fn deleted(&mut self, uids: &[u32], permanent: bool) {
        self.remove_messages(uids);
        self.status = if permanent {
            format!("Đã xoá vĩnh viễn {} thư", uids.len())
        } else {
            format!("Đã chuyển {} thư vào Thùng rác", uids.len())
        };
    }

    fn remove_messages(&mut self, uids: &[u32]) {
        if let Some(snapshot) = &mut self.snapshot {
            let old_count = snapshot.headers.len();
            let unread_removed = snapshot
                .headers
                .iter()
                .filter(|h| uids.contains(&h.uid) && h.unread)
                .count();
            snapshot.headers.retain(|h| !uids.contains(&h.uid));
            snapshot.unseen_uids.retain(|uid| !uids.contains(uid));
            snapshot.total = snapshot
                .total
                .saturating_sub((old_count - snapshot.headers.len()) as u32);
            snapshot.unread = snapshot.unread.saturating_sub(unread_removed);
            if self.folder == "INBOX" {
                self.inbox_unread = snapshot.unread;
            }
        }
        self.selected_uids.retain(|uid| !uids.contains(uid));
        if self.selected.is_some_and(|uid| uids.contains(&uid)) {
            self.body = None;
            self.selected = None;
            self.viewer.invalidate();
        }
        if let Some(snapshot) = &self.snapshot {
            self.folder_cache
                .insert(self.folder.clone(), snapshot.clone());
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(Command::Delete {
            folder, view, uids, ..
        }) = &self.delete_confirmation
        else {
            return;
        };
        if folder != &self.folder || *view != self.view_epoch {
            self.delete_confirmation = None;
            return;
        }
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("delete-confirmation")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(format!("Xoá vĩnh viễn {} thư?", uids.len()));
            ui.label("Các thư đã chọn sẽ bị xoá khỏi Thùng rác trên máy chủ. Thao tác này không thể hoàn tác.");
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                cancel = ui.button("Huỷ").clicked();
                confirm = ui.add_enabled(!self.busy, egui::Button::new(RichText::new("Xoá vĩnh viễn").color(Color32::WHITE)).fill(ERROR)).clicked();
            });
        });
        if confirm {
            if let Some(command) = self.delete_confirmation.take() {
                self.command(command);
            }
        } else if cancel || modal.should_close() {
            self.delete_confirmation = None;
        }
    }

    fn download_attachment(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some((index, open)) = self.save_attachment.take() else {
            return;
        };
        let Some(attachment) = self
            .body
            .as_ref()
            .and_then(|body| body.attachments.get(index))
        else {
            return;
        };
        if open {
            let directory = if self.preview {
                Ok(std::env::temp_dir().join("RgMail-preview-attachments"))
            } else {
                platform::known_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads)
                    .map(|directory| directory.join("RgMail"))
            };
            let directory = match directory {
                Ok(directory) => directory,
                Err(error) => {
                    self.error = Some(format!("Không tìm được thư mục tải xuống: {error:#}"));
                    return;
                }
            };
            let data = attachment.data.clone();
            let name = attachment.name.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.download_result = Some(rx);
            let repaint = ctx.clone();
            self.status = "Đang tải và mở tệp đính kèm…".into();
            std::thread::spawn(move || {
                let result = crate::attachments::save_unique(&directory, &name, &data)
                    .map(|path| (path, true))
                    .map_err(|error| format!("Không tải được tệp: {error:#}"));
                let _ = tx.send(result);
                repaint.request_repaint();
            });
            return;
        }
        match platform::attachment_destination(frame, &attachment.name) {
            Ok(Some(path)) => {
                let data = attachment.data.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                self.download_result = Some(rx);
                let repaint = ctx.clone();
                self.status = "Đang lưu tệp đính kèm…".into();
                std::thread::spawn(move || {
                    let result = crate::attachments::save(&path, &data)
                        .map(|()| (path, false))
                        .map_err(|e| format!("Không lưu được tệp: {e}"));
                    let _ = tx.send(result);
                    repaint.request_repaint();
                });
            }
            Ok(None) => {}
            Err(error) => self.error = Some(format!("Không mở được hộp thoại lưu tệp: {error:#}")),
        }
        ctx.request_repaint();
    }

    fn select_folder(&mut self, folder: String) {
        if self.busy || self.folder == folder {
            return;
        }
        if self.preview {
            if let Some(snapshot) = &self.snapshot {
                self.folder_cache
                    .insert(self.folder.clone(), snapshot.clone());
            }
        }
        self.view_epoch += 1;
        self.folder = folder.clone();
        self.selected = None;
        self.body = None;
        self.snapshot = self.folder_cache.get(&folder).cloned();
        self.selected_uids.clear();
        self.query.clear();
        self.unread_only = false;
        self.remote_images = false;
        if self.preview || self.snapshot.is_none() {
            self.command(Command::SelectFolder {
                folder,
                view: self.view_epoch,
            });
        } else if self
            .tx
            .send(Command::SelectFolder {
                folder,
                view: self.view_epoch,
            })
            .is_err()
        {
            self.error = Some("Tiến trình đồng bộ đã dừng. Hãy khởi động lại RgMail.".into());
        }
    }

    fn folder_name(&self) -> String {
        self.folders
            .iter()
            .find(|f| f.path == self.folder)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| crate::mail::decode_folder_name(&self.folder))
    }

    fn mark_read(&mut self, all: bool) {
        if let Some(snapshot) = &self.snapshot {
            let uids = if all {
                None
            } else {
                Some(self.selected_uids.iter().copied().collect())
            };
            self.command(Command::MarkRead {
                folder: self.folder.clone(),
                view: self.view_epoch,
                validity: snapshot.validity,
                uids,
            });
        }
    }

    fn open_message(&mut self, uid: u32, validity: u32) {
        self.selected = Some(uid);
        self.body = None;
        self.remote_images = false;
        self.viewer.invalidate();
        self.pending_read = Some(MessageTarget { uid, validity });
        self.start_pending_read();
    }

    fn start_pending_read(&mut self) {
        if self.busy {
            return;
        }
        let Some(MessageTarget { uid, validity }) = self.pending_read.take() else {
            return;
        };
        if self.selected != Some(uid) {
            return;
        }
        self.command(Command::Read {
            folder: self.folder.clone(),
            view: self.view_epoch,
            uid,
            validity,
        });
    }

    fn mark_message(&mut self, uid: u32, validity: u32, unread: bool) {
        self.command(Command::Mark {
            folder: self.folder.clone(),
            view: self.view_epoch,
            uid,
            validity,
            unread,
        });
    }

    fn follow_notification(&mut self) {
        if self.busy || self.notification_target.is_none() {
            return;
        }
        if self.folder != "INBOX" {
            self.select_folder("INBOX".into());
            if self.busy {
                return;
            }
        }
        let target = self.notification_target.take().flatten();
        if let (Some(target), Some(snapshot)) = (target, &self.snapshot) {
            if snapshot.validity == target.validity
                && snapshot
                    .headers
                    .iter()
                    .any(|header| header.uid == target.uid)
            {
                self.open_message(target.uid, target.validity);
            }
        }
    }

    fn receive(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Inbox(rev, inbox, preview) if rev == self.revision => {
                    self.inbox_unread = inbox.unread;
                    self.folder_cache.insert("INBOX".into(), inbox.clone());
                    let uids = self.tracker.observe(&inbox);
                    if !uids.is_empty() && self.settings.as_ref().is_some_and(|s| s.notifications) {
                        let latest = inbox
                            .headers
                            .iter()
                            .filter(|header| uids.contains(&header.uid))
                            .max_by_key(|header| header.uid);
                        let sender = latest
                            .map(|header| sender_name(&header.from))
                            .unwrap_or_else(|| "Thư mới".into());
                        let subject = latest
                            .map(|header| header.subject.as_str())
                            .unwrap_or("Mở hộp thư đến để xem thư mới");
                        let account = self
                            .settings
                            .as_ref()
                            .map(|settings| settings.email.as_str())
                            .unwrap_or_default();
                        let target = latest.map(|header| MessageTarget {
                            uid: header.uid,
                            validity: inbox.validity,
                        });
                        self.notifications.push(
                            MailNotice::new(uids.len(), &sender, subject, account, target)
                                .with_preview(&preview),
                        );
                    }
                }
                Event::Cached(rev, snapshot) if rev == self.revision => {
                    if snapshot.folder == self.folder && !self.busy {
                        if self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.validity != snapshot.validity)
                        {
                            self.body = None;
                            self.selected = None;
                            self.selected_uids.clear();
                            self.viewer.invalidate();
                        }
                        self.selected_uids
                            .retain(|uid| snapshot.headers.iter().any(|h| h.uid == *uid));
                        self.snapshot = Some(snapshot.clone());
                    }
                    self.folder_cache.insert(snapshot.folder.clone(), snapshot);
                }
                Event::Moved(rev, view, uids, destination)
                    if rev == self.revision && view == self.view_epoch =>
                {
                    self.folder_cache.remove(&destination);
                    self.remove_messages(&uids);
                    self.status = format!("Đã chuyển {} thư", uids.len());
                }
                Event::Quota(rev, result) if rev == self.revision => match result {
                    Ok(Some(quota)) => {
                        self.quota = Some(quota);
                        self.quota_notice.clear();
                    }
                    Ok(None) => {
                        self.quota = None;
                        self.quota_notice = "Máy chủ không cung cấp dung lượng".into();
                    }
                    Err(_) => {
                        self.quota = None;
                        self.quota_notice = "Chưa đọc được dung lượng".into();
                    }
                },
                Event::Folders(rev, folders) if rev == self.revision => self.folders = folders,
                Event::Busy(rev, view) if rev == self.revision && view == self.view_epoch => {
                    self.busy = true;
                    self.status = "Đang xử lý…".into();
                }
                Event::Snapshot(rev, view, snapshot)
                    if rev == self.revision
                        && view == self.view_epoch
                        && snapshot.folder == self.folder =>
                {
                    if self
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.validity != snapshot.validity)
                    {
                        self.body = None;
                        self.selected = None;
                        self.viewer.invalidate();
                    }
                    self.selected_uids
                        .retain(|uid| snapshot.headers.iter().any(|h| h.uid == *uid));
                    self.folder_cache
                        .insert(snapshot.folder.clone(), snapshot.clone());
                    self.snapshot = Some(snapshot);
                    self.busy = false;
                    self.error = None;
                    self.status = "Hộp thư đã sẵn sàng".into();
                    self.last_sync = Some(SystemTime::now());
                    if self.settings_open && self.settings_tab == SettingsTab::Account {
                        self.settings_notice =
                            Some("Đã kết nối. Hộp thư của bạn đã sẵn sàng.".into());
                        self.settings_error = None;
                    }
                }
                Event::Body(rev, view, body)
                    if rev == self.revision
                        && view == self.view_epoch
                        && self.selected == Some(body.uid)
                        && self.pending_read.is_none() =>
                {
                    self.body = Some(body)
                }
                Event::Marked(rev, view, count)
                    if rev == self.revision && view == self.view_epoch =>
                {
                    self.selected_uids.clear();
                    self.status = format!(
                        "Đã đánh dấu {count} thư là đã đọc trong {}",
                        self.folder_name()
                    );
                }
                Event::Deleted(rev, view, uids, permanent)
                    if rev == self.revision && view == self.view_epoch =>
                {
                    for target in self.folders.iter().filter(|folder| folder.trash) {
                        self.folder_cache.remove(&target.path);
                    }
                    self.deleted(&uids, permanent);
                }
                Event::Sent(rev) if rev == self.revision => {
                    self.busy = false;
                    self.compose_open = false;
                    self.draft = Draft::default();
                    self.status = "Đã gửi thư. Đang lưu bản sao vào Đã gửi…".into();
                }
                Event::InvalidateFolder(rev, path) if rev == self.revision => {
                    self.folder_cache.remove(&path);
                    if self.folder == path {
                        self.snapshot = None;
                        self.selected = None;
                        self.body = None;
                        self.selected_uids.clear();
                        self.viewer.invalidate();
                    }
                }
                Event::SentStored(rev, warning) if rev == self.revision => {
                    if let Some(warning) = warning {
                        self.error = Some(format!("Email đã được gửi, không gửi lại. Bản sao Đã gửi sẽ tự đồng bộ lại: {warning}"));
                        self.status = "Đã gửi thư; đang chờ đồng bộ bản sao Đã gửi.".into();
                    } else {
                        self.error = None;
                        self.status = "Đã gửi và lưu bản sao vào Đã gửi.".into();
                    }
                }
                Event::Error(rev, view, error)
                    if rev == self.revision && view == self.view_epoch =>
                {
                    if self.settings_open && self.settings_tab == SettingsTab::Account {
                        self.settings_error = Some(error.clone());
                        self.settings_notice = None;
                    }
                    self.error = Some(error);
                    self.busy = false;
                    self.status = "Đồng bộ sẽ tự thử lại. Thư gửi không tự gửi lại.".into();
                }
                _ => {}
            }
        }
    }
    fn open_settings(&mut self, opener: egui::Id) {
        self.edit = self.settings.clone().unwrap_or_default();
        self.password.zeroize();
        self.settings_error = None;
        self.settings_notice = None;
        if self.edit.apply_vnpt_preset() {
            self.settings_notice =
                Some("Đã tự điền máy chủ VNPT. Bấm Lưu và kết nối để áp dụng.".into());
        }
        self.settings_tab = if self.settings.is_some() {
            SettingsTab::Application
        } else {
            SettingsTab::Account
        };
        self.settings_open = true;
        self.settings_focus = true;
        self.settings_opener = Some(opener);
        match startup::is_enabled() {
            Ok(value) => {
                self.startup_enabled = value;
                self.startup_error = None;
            }
            Err(e) => self.startup_error = Some(e.to_string()),
        }
    }

    fn check_update_from_tray(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            self.open_settings(egui::Id::new("tray-update"));
        }
        self.settings_tab = SettingsTab::Application;
        self.settings_focus = false;
        self.focus_updates = true;
        if !self.preview && !self.updater.ready() {
            self.updater.check(ctx);
        }
    }

    fn sidebar(&mut self, ctx: &egui::Context, compact: bool) {
        let default_width = if compact { 176.0 } else { 208.0 };
        const COLLAPSED: f32 = 72.0;
        const MIN_EXPANDED: f32 = 176.0;
        let width = if self.sidebar_collapsed {
            COLLAPSED
        } else {
            self.sidebar_width.unwrap_or(default_width)
        };
        egui::SidePanel::left("sidebar")
            .exact_width(width)
            .resizable(false)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(16.0))
            .show(ctx, |ui| {
                // Only pointer gestures change the width. Layout measurements can
                // fluctuate with DPI rounding and must never trigger another resize.
                let mut edge = ui.max_rect().expand(16.0);
                edge.set_left(edge.right() - 8.0);
                let drag = ui
                    .interact(edge, ui.id().with("folder-resize"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                if drag.hovered() || drag.dragged() {
                    ui.painter().vline(
                        edge.right() - 1.0,
                        edge.y_range(),
                        egui::Stroke::new(2.0_f32, PRIMARY),
                    );
                }
                if drag.dragged() || drag.drag_stopped() {
                    if let Some(pos) = drag.interact_pointer_pos() {
                        let requested = pos.x - (edge.right() - width);
                        self.sidebar_collapsed = requested < MIN_EXPANDED - 16.0;
                        if !self.sidebar_collapsed {
                            self.sidebar_width = Some(requested.clamp(MIN_EXPANDED, 300.0));
                        }
                        ctx.request_repaint();
                    }
                }
                if width == COLLAPSED {
                    if ui
                        .add_sized([40.0, 32.0], egui::Button::new("▶"))
                        .on_hover_text("Mở rộng thanh thư mục")
                        .clicked()
                    {
                        self.sidebar_collapsed = false;
                        ctx.request_repaint();
                    }
                    return;
                }
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(28.0, 28.0)));
                    ui.label(RichText::new("RgMail").size(20.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized([28.0, 28.0], egui::Button::new("◀"))
                            .on_hover_text("Thu gọn thanh thư mục")
                            .clicked()
                        {
                            self.sidebar_collapsed = true;
                            ctx.request_repaint();
                        }
                    });
                });
                ui.add_space(16.0);
                if ui
                    .add_enabled(
                        self.settings.is_some() && !self.updater.busy && !self.updater.ready(),
                        primary("Soạn thư").min_size(egui::vec2(ui.available_width(), 42.0)),
                    )
                    .clicked()
                {
                    self.compose_open = true;
                }
                ui.add_space(16.0);
                let height = (ui.available_height() - 224.0).max(80.0);
                egui::ScrollArea::vertical()
                    .id_salt("folder-list")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        muted(ui, "Thư mục");
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if let Some(path) = folder_tree(
                            ui,
                            &self.folders,
                            None,
                            &self.folder,
                            self.inbox_unread,
                            self.snapshot.as_ref().map(|s| s.unread).unwrap_or(0),
                            !self.busy,
                        ) {
                            self.select_folder(path);
                        }
                        if self.folders.len() == 1 && self.busy {
                            muted(ui, "Đang tải thư mục…");
                        }
                    });
                if let Some((payload, destination)) = ctx.data_mut(|data| {
                    data.remove_temp::<(DragMail, String)>(egui::Id::new("mail-move-drop"))
                }) {
                    if !self.busy
                        && payload.folder == self.folder
                        && payload.view == self.view_epoch
                    {
                        self.command(Command::Move {
                            folder: payload.folder,
                            view: payload.view,
                            validity: payload.validity,
                            uids: payload.uids,
                            destination,
                        });
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if ui
                        .add_sized(
                            [ui.available_width(), 40.0],
                            egui::Button::new("Thoát ứng dụng"),
                        )
                        .clicked()
                    {
                        self.exiting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    let r = ui.add_sized(
                        [ui.available_width(), 40.0],
                        egui::Button::new("Cài đặt ứng dụng"),
                    );
                    if r.clicked() {
                        self.open_settings(r.id);
                    }
                    ui.separator();
                    if self.settings.is_some() {
                        quota_status(ui, self.quota, &self.quota_notice);
                    }
                    if let Some(settings) = &self.settings {
                        let name = if settings.display_name.is_empty() {
                            "Tài khoản của bạn"
                        } else {
                            &settings.display_name
                        };
                        ui.add(
                            egui::Label::new(RichText::new(&settings.email).small().color(MUTED))
                                .truncate(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(crate::mail::display_text(name)).strong(),
                            )
                            .truncate(),
                        );
                    } else {
                        muted(ui, "Chưa thêm tài khoản");
                    }
                });
            });
    }

    fn inbox_content(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(self.folder_name()).size(20.0).strong());
            if let Some(snapshot) = &self.snapshot {
                muted(ui, &snapshot.total.to_string());
            }
        });
        ui.add_space(4.0);
        let label = ui.label(RichText::new("Tìm thư").small().color(MUTED));
        ui.add_sized(
            [ui.available_width(), 38.0],
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Người gửi hoặc tiêu đề…")
                .margin(egui::vec2(10.0, 9.0)),
        )
        .labelled_by(label.id);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.unread_only, false, "Tất cả");
            let unread = self.snapshot.as_ref().map(|s| s.unread).unwrap_or(0);
            ui.selectable_value(&mut self.unread_only, true, format!("Chưa đọc ({unread})"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.busy {
                    ui.spinner();
                }
                if ui
                    .add_enabled(
                        !self.busy && self.settings.is_some(),
                        egui::Button::new("Đồng bộ").frame(false),
                    )
                    .clicked()
                {
                    self.command(Command::Refresh);
                }
            });
        });
        ui.separator();
        let Some(snapshot) = &self.snapshot else {
            ui.add_space(24.0);
            envelope(ui, 44.0, MUTED);
            ui.label(
                RichText::new(if self.busy {
                    "Đang tải thư…"
                } else if self.settings.is_some() {
                    "Chưa tải được thư mục"
                } else {
                    "Hộp thư đang chờ bạn"
                })
                .strong(),
            );
            muted(
                ui,
                if self.settings.is_some() {
                    "Kiểm tra kết nối hoặc bấm Đồng bộ để thử lại."
                } else {
                    "Thêm tài khoản email công ty để bắt đầu."
                },
            );
            if self.settings.is_none() {
                let r = ui.add(primary("Thêm tài khoản"));
                if r.clicked() {
                    self.open_settings(r.id);
                    self.settings_tab = SettingsTab::Account;
                }
            }
            return;
        };
        let validity = snapshot.validity;
        let total_unread = snapshot.unread;
        let query = crate::mail::display_text(&self.query).to_lowercase();
        let headers: Vec<_> = snapshot
            .headers
            .iter()
            .filter(|h| {
                (!self.unread_only || h.unread)
                    && (query.is_empty()
                        || h.from.to_lowercase().contains(&query)
                        || h.subject.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        let mut all =
            !headers.is_empty() && headers.iter().all(|h| self.selected_uids.contains(&h.uid));
        ui.horizontal_wrapped(|ui| {
            let select = ui.add_enabled(
                !self.busy && !headers.is_empty(),
                egui::Checkbox::without_text(&mut all),
            );
            select.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    !self.busy && !headers.is_empty(),
                    all,
                    "Chọn tất cả thư đang hiển thị",
                )
            });
            if select.changed() {
                for h in &headers {
                    if all {
                        self.selected_uids.insert(h.uid);
                    } else {
                        self.selected_uids.remove(&h.uid);
                    }
                }
            }
            if self.selected_uids.is_empty() {
                ui.label(
                    RichText::new(format!("{} thư", headers.len()))
                        .small()
                        .color(MUTED),
                );
                if ui
                    .add_enabled(
                        !self.busy && total_unread > 0,
                        egui::Button::new("Đọc tất cả").frame(false),
                    )
                    .clicked()
                {
                    self.mark_read(true);
                }
            } else {
                ui.label(
                    RichText::new(format!("{} đã chọn", self.selected_uids.len()))
                        .size(15.0)
                        .strong(),
                );
                if ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new(RichText::new("Đánh dấu đã đọc").size(15.0))
                            .min_size(egui::vec2(0.0, 38.0)),
                    )
                    .clicked()
                {
                    self.mark_read(false);
                }
                if ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new(RichText::new("Xoá").size(15.0).color(ERROR))
                            .min_size(egui::vec2(60.0, 38.0)),
                    )
                    .clicked()
                {
                    self.request_delete(self.selected_uids.iter().copied().collect());
                }
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.menu_button("Di chuyển tới", |ui| {
                        let targets: Vec<_> = self
                            .folders
                            .iter()
                            .filter(|f| f.selectable && f.path != self.folder && !f.trash)
                            .cloned()
                            .collect();
                        for target in targets {
                            if ui.button(&target.name).clicked() {
                                self.command(Command::Move {
                                    folder: self.folder.clone(),
                                    view: self.view_epoch,
                                    validity,
                                    uids: self.selected_uids.iter().copied().collect(),
                                    destination: target.path,
                                });
                                ui.close_menu();
                            }
                        }
                    });
                });
            }
        });
        ui.add_space(4.0);
        if headers.is_empty() {
            ui.add_space(20.0);
            ui.label(
                RichText::new(if !query.is_empty() {
                    "Không tìm thấy thư"
                } else if self.unread_only && total_unread == 0 {
                    "Bạn đã đọc hết thư trong thư mục"
                } else {
                    "Không có thư trong danh sách hiện tại"
                })
                .strong(),
            );
            muted(
                ui,
                if !query.is_empty() {
                    "Thử từ khóa khác hoặc xóa tìm kiếm."
                } else if total_unread > 0 {
                    "Vẫn có thư chưa đọc ngoài danh sách 150 thư gần nhất."
                } else {
                    "Thư mới sẽ xuất hiện sau lần đồng bộ tiếp theo."
                },
            );
        }
        egui::ScrollArea::vertical()
            .id_salt(("messages", &self.folder))
            .auto_shrink([false, false])
            .show_rows(ui, 88.0, headers.len(), |ui, range| {
                for header in &headers[range] {
                    let r = ui
                        .horizontal(|ui| {
                            let mut checked = self.selected_uids.contains(&header.uid);
                            let r = ui.add_enabled(
                                !self.busy,
                                egui::Checkbox::without_text(&mut checked),
                            );
                            r.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Checkbox,
                                    !self.busy,
                                    checked,
                                    format!("Chọn thư: {}", header.subject),
                                )
                            });
                            if r.changed() {
                                if checked {
                                    self.selected_uids.insert(header.uid);
                                } else {
                                    self.selected_uids.remove(&header.uid);
                                }
                            }
                            mail_row(ui, header, self.selected == Some(header.uid), true)
                        })
                        .inner;
                    if !self.busy && r.drag_started() {
                        r.dnd_set_drag_payload(DragMail {
                            folder: self.folder.clone(),
                            view: self.view_epoch,
                            validity,
                            uids: if self.selected_uids.contains(&header.uid) {
                                self.selected_uids.iter().copied().collect()
                            } else {
                                vec![header.uid]
                            },
                        });
                    }
                    if !self.busy && r.dragged() {
                        egui::show_tooltip_at_pointer(
                            ui.ctx(),
                            ui.layer_id(),
                            r.id.with("drag-label"),
                            |ui| {
                                let count = egui::DragAndDrop::payload::<DragMail>(ui.ctx())
                                    .map_or(1, |p| p.uids.len());
                                ui.label(format!(
                                    "Di chuyển {count} thư · thả vào thư mục bên trái"
                                ));
                            },
                        );
                    }
                    if r.clicked() {
                        self.open_message(header.uid, validity);
                    }
                    r.context_menu(|ui| {
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Mở thư"))
                            .clicked()
                        {
                            self.open_message(header.uid, validity);
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(
                                !self.busy && header.unread,
                                egui::Button::new("Đánh dấu đã đọc"),
                            )
                            .clicked()
                        {
                            self.mark_message(header.uid, validity, false);
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(
                                !self.busy && !header.unread,
                                egui::Button::new("Đánh dấu chưa đọc"),
                            )
                            .clicked()
                        {
                            self.mark_message(header.uid, validity, true);
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Xoá thư"))
                            .clicked()
                        {
                            self.request_delete(vec![header.uid]);
                            ui.close_menu();
                        }
                    });
                }
            });
    }

    fn reader(&mut self, ctx: &egui::Context, compact: bool) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::WHITE).inner_margin(16.0)).show(ctx,|ui| {
            if let Some(error)=&self.error { notice(ui,&format!("Chưa hoàn tất: {error}"),true); ui.add_space(8.0); }
            if let Some(error)=&self.shell_error { notice(ui,&format!("Tích hợp Windows: {error}"),true); ui.add_space(8.0); }
            if compact&&ui.button("Quay lại danh sách thư").clicked() { self.selected=None; self.body=None; return; }
            let Some(body)=&self.body else {
                ui.add_space((ui.available_height()*0.2).max(20.0));
                ui.vertical_centered(|ui| { envelope(ui,60.0,PRIMARY); ui.add_space(16.0); ui.heading(if self.busy&&self.selected.is_some(){"Đang mở thư…"}else{"Chọn thư để đọc"}); muted(ui,"Nội dung email sẽ hiển thị tại đây."); });
                return;
            };
            let uid=body.uid;
            let unread=self.snapshot.as_ref().and_then(|s|s.headers.iter().find(|h|h.uid==uid)).is_some_and(|h|h.unread);
            let mut reply=false; let mut mark=None; let mut delete=false;
            egui::ScrollArea::vertical()
                .id_salt(("reader-header", &self.folder, uid))
                .max_height((ui.available_height() * 0.3).min(180.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&body.subject).size(20.0).strong()).wrap());
                    egui::CollapsingHeader::new(format!("Từ: {}", sender_name(&body.from)))
                        .id_salt(("message-details", &self.folder, uid))
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(&body.from).wrap());
                            muted(ui, &format!("Đến: {}", body.to));
                            muted(ui, &crate::dates::full(&body.date));
                        });
                    if !body.attachments.is_empty() {
                        for (index, attachment) in body.attachments.iter().enumerate() {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(self.download_result.is_none(), egui::Button::new("Tải xuống").small()).clicked() {
                                    self.save_attachment = Some((index, false));
                                }
                                muted(ui, &format!("{} KB", attachment.data.len().div_ceil(1024)));
                                if ui.add_enabled(self.download_result.is_none(), egui::Button::new(RichText::new(&attachment.name).small().color(PRIMARY)).frame(false).truncate()).on_hover_text("Tải xuống và mở bằng ứng dụng mặc định").clicked() {
                                    self.save_attachment = Some((index, true));
                                }
                            });
                        }
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                reply=ui.add_enabled(!self.busy,primary("Trả lời").min_size(egui::vec2(0.0, 32.0))).clicked();
                if ui.add_enabled(!self.busy,egui::Button::new(if unread {"Đánh dấu đã đọc"} else {"Đánh dấu chưa đọc"}).frame(false)).clicked(){mark=Some(!unread);}
                delete=ui.add_enabled(!self.busy,egui::Button::new("Xoá").frame(false)).clicked();
                if body.html.is_some() {
                    ui.separator();
                    ui.selectable_value(&mut self.formatted,true,"Định dạng gốc");
                    ui.selectable_value(&mut self.formatted,false,"Văn bản");
                }
            });
            if self.formatted && body.html.is_some() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.remote_images,"Tải ảnh bên ngoài");
                    ui.checkbox(&mut self.readable_font,"Font dễ đọc");
                });
            }
            if self.formatted&&body.html.is_some()&&self.viewer.error.is_none() {
                let (rect,_)=ui.allocate_exact_size(egui::vec2(ui.available_width(),ui.available_height().max(40.0)),egui::Sense::hover());
                let clipped=rect.intersect(ui.clip_rect());
                if clipped.width()>1.0&&clipped.height()>1.0 { self.html_rect=Some(clipped); }
                ui.painter().rect_filled(clipped,0.0,Color32::WHITE);
            } else {
                if self.viewer.error.is_some()&&body.html.is_some() {
                    muted(ui,"Chưa mở được định dạng HTML. Đang hiển thị văn bản; hãy kiểm tra Microsoft Edge WebView2 Runtime.");
                    if ui.button("Thử lại định dạng").clicked() { self.viewer.invalidate(); }
                }
                egui::ScrollArea::vertical().id_salt(("plain-body",&self.folder,uid)).auto_shrink([false,false]).show(ui,|ui| {
                    ui.set_max_width(ui.available_width().min(780.0)); ui.add(egui::Label::new(&body.text).wrap().selectable(true));
                });
            }
            if reply {
                let to=mailparse::addrparse(&body.from).ok().and_then(|list|list.iter().find_map(|a|if let mailparse::MailAddr::Single(i)=a{Some(i.addr.clone())}else{None})).unwrap_or_default();
                let subject=if body.subject.to_lowercase().starts_with("re:"){body.subject.clone()}else{format!("Re: {}",body.subject)};
                self.draft=Draft{to,subject,..Default::default()}; self.compose_open=true;
            }
            if let Some(unread)=mark { if let Some(snapshot)=&self.snapshot { self.mark_message(uid,snapshot.validity,unread); } }
            if delete { self.request_delete(vec![uid]); }
        });
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut close = false;
        let mut account = false;
        let mut preferences = false;
        let modal = egui::Modal::new(egui::Id::new("settings-modal"))
            .frame(ui::surface().inner_margin(24.0))
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 96.0).clamp(320.0, 570.0));
                ui.horizontal(|ui| {
                    ui.heading("Cài đặt");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("Đóng").clicked();
                    });
                });
                muted(ui, "Thiết lập một lần, nhẹ nhàng mỗi ngày.");
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(
                            self.settings_tab == SettingsTab::Account,
                            "Tài khoản email",
                        )
                        .clicked()
                    {
                        self.settings_tab = SettingsTab::Account;
                        self.settings_focus = true;
                        self.settings_error = None;
                        self.settings_notice = None;
                    }
                    if ui
                        .selectable_label(
                            self.settings_tab == SettingsTab::Application,
                            "Ứng dụng & Windows",
                        )
                        .clicked()
                    {
                        self.settings_tab = SettingsTab::Application;
                        self.settings_focus = true;
                        self.settings_error = None;
                        self.settings_notice = None;
                    }
                });
                ui.separator();
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .id_salt(("settings-scroll", self.settings_tab as u8))
                    .max_height((ctx.screen_rect().height() - 280.0).clamp(180.0, 540.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if self.settings_tab == SettingsTab::Account {
                            self.account_form(ui);
                        } else {
                            self.application_form(ui);
                        }
                        if let Some(e) = &self.settings_error {
                            ui.add_space(8.0);
                            notice(ui, e, true);
                        }
                        if let Some(s) = &self.settings_notice {
                            ui.add_space(8.0);
                            notice(ui, s, false);
                        }
                    });
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if self.settings_tab == SettingsTab::Account {
                        account = ui
                            .add_enabled(
                                !self.busy && !self.preview,
                                primary(if self.busy {
                                    "Đang xử lý…"
                                } else {
                                    "Lưu và kết nối"
                                }),
                            )
                            .clicked();
                    } else {
                        preferences = ui
                            .add_enabled(
                                self.settings.is_some() && !self.busy && !self.preview,
                                primary("Lưu tùy chọn nhận thư"),
                            )
                            .clicked();
                    }
                    if ui.button("Hủy / đóng").clicked() {
                        close = true;
                    }
                });
            });
        self.settings_focus = false;
        if account {
            self.save_account();
        }
        if preferences {
            self.save_preferences();
        }
        if close || modal.should_close() {
            self.close_settings(ctx);
        }
    }

    fn account_form(&mut self, ui: &mut egui::Ui) {
        section(
            ui,
            "Tài khoản của bạn",
            "Dùng thông tin IMAP/SMTP do công ty cung cấp.",
        );
        let r = input(
            ui,
            "Địa chỉ email",
            &mut self.edit.email,
            "you@company.com",
            false,
        );
        if self.settings_focus {
            r.request_focus();
        }
        if r.changed() && self.edit.apply_vnpt_preset() {
            self.settings_notice = Some(
                "Đã tự điền IMAP email.vnpt.vn:993 và SMTP email.vnpt.vn:587 (STARTTLS).".into(),
            );
        }
        ui.add_space(4.0);
        ui.columns(2, |c| {
            input(
                &mut c[0],
                "Tên hiển thị",
                &mut self.edit.display_name,
                "Tên của bạn",
                false,
            );
            input(
                &mut c[1],
                "Tên đăng nhập",
                &mut self.edit.username,
                "Để trống để dùng email",
                false,
            );
        });
        input(
            ui,
            "Mật khẩu",
            &mut self.password,
            "Để trống để giữ mật khẩu đã lưu",
            true,
        );
        muted(ui, "Mật khẩu được lưu trong Windows Credential Manager.");
        ui.add_space(16.0);
        section(
            ui,
            "Máy chủ thư",
            "IMAP nhận thư; SMTP gửi thư bằng cùng tài khoản.",
        );
        ui.columns(2, |c| {
            input(
                &mut c[0],
                "Máy chủ IMAP",
                &mut self.edit.imap_host,
                "mail.company.com",
                false,
            );
            input(
                &mut c[1],
                "Máy chủ SMTP",
                &mut self.edit.smtp_host,
                "smtp.company.com",
                false,
            );
        });
        ui.columns(2, |c| {
            c[0].horizontal(|ui| {
                let l = ui.label("Cổng IMAP");
                ui.add(egui::DragValue::new(&mut self.edit.imap_port).range(1..=65535))
                    .labelled_by(l.id);
            });
            c[1].horizontal(|ui| {
                let l = ui.label("Cổng SMTP");
                ui.add(egui::DragValue::new(&mut self.edit.smtp_port).range(1..=65535))
                    .labelled_by(l.id);
            });
        });
        ui.add_space(4.0);
        ui.checkbox(
            &mut self.edit.smtp_starttls,
            "SMTP dùng STARTTLS (thường cổng 587)",
        );
        muted(ui, "IMAP: TLS trực tiếp, thường cổng 993. SMTP: bỏ chọn STARTTLS nếu dùng TLS trực tiếp cổng 465.");
    }

    fn application_form(&mut self, ui: &mut egui::Ui) {
        if std::mem::take(&mut self.focus_updates) {
            ui.scroll_to_cursor(Some(egui::Align::TOP));
        }
        section(
            ui,
            "Phiên bản & cập nhật",
            &format!("RgMail {}", updater::VERSION),
        );
        ui.label("Tự kiểm tra bản mới từ GitHub Releases sau khi mở ứng dụng và mỗi 6 giờ.");
        egui::CollapsingHeader::new("Truy cập repository riêng tư").show(ui, |ui| {
            muted(ui, "Token GitHub chỉ cần quyền Contents: Read cho rampage972/mail. Token được lưu riêng trong Windows Credential Manager.");
            let label = ui.label("Token cập nhật GitHub");
            ui.add(egui::TextEdit::singleline(&mut self.update_token).password(true).hint_text("Không nhập mật khẩu email").desired_width(ui.available_width())).labelled_by(label.id);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.preview && !self.updater.busy, egui::Button::new("Lưu token cập nhật")).clicked() {
                    match updater::save_token(&self.update_token) {
                        Ok(()) => { self.update_token.zeroize(); self.updater.check(ui.ctx()); },
                        Err(error) => self.updater.notice = format!("Không lưu được token: {error:#}"),
                    }
                }
                if ui.add_enabled(!self.preview && !self.updater.busy, egui::Button::new("Xoá token cập nhật")).clicked() {
                    match updater::remove_token() {
                        Ok(()) => { self.update_token.zeroize(); self.updater.notice = "Đã xoá token cập nhật".into(); },
                        Err(error) => self.updater.notice = format!("Không xoá được token: {error:#}"),
                    }
                }
            });
        });
        if !self.updater.notice.is_empty() {
            muted(ui, &self.updater.notice);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!self.preview && !self.updater.busy, egui::Button::new("Kiểm tra cập nhật")).clicked() { self.updater.check(ui.ctx()); }
            if let Some(update) = &self.updater.available {
                ui.label(format!("Phiên bản mới: {}", update.version));
                let idle = !self.busy && !self.compose_open && self.draft.is_empty() && self.download_result.is_none();
                if ui.add_enabled(!self.preview && !self.updater.busy && idle, primary("Cập nhật và khởi động lại")).clicked() { self.updater.download(ui.ctx()); }
                if !idle { muted(ui, "Hãy hoàn tất thao tác và gửi hoặc xoá nội dung bản nháp trước khi cập nhật."); }
            }
            if self.updater.busy { ui.spinner(); }
        });
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(12.0);
        section(
            ui,
            "Khởi động & chạy nền",
            "Sẵn sàng nhận thư khi bạn bắt đầu làm việc.",
        );
        let old = self.startup_enabled;
        let r = ui.add_enabled(
            !self.preview && self.startup_error.is_none(),
            egui::Checkbox::new(&mut self.startup_enabled, "Khởi động cùng Windows"),
        );
        if self.settings_focus {
            r.request_focus();
        }
        if r.changed() {
            match startup::set_enabled(self.startup_enabled) {
                Ok(()) => {
                    self.settings_notice = Some(
                        if self.startup_enabled {
                            "Đã bật. RgMail sẽ tự mở thu nhỏ sau khi bạn đăng nhập Windows."
                        } else {
                            "Đã tắt khởi động cùng Windows."
                        }
                        .into(),
                    );
                    self.settings_error = None;
                }
                Err(e) => {
                    self.startup_enabled = old;
                    self.settings_error = Some(format!("{e:#}"));
                }
            }
        }
        muted(ui, "Áp dụng ngay, không cần lưu tài khoản. Ứng dụng mở thu nhỏ và tiếp tục nhận thư. Nếu Windows đã chặn mục khởi động, hãy bật lại trong Settings > Apps > Startup.");
        if let Some(e) = &self.startup_error {
            notice(ui, e, true);
            if ui.button("Kiểm tra lại").clicked() {
                match startup::is_enabled() {
                    Ok(v) => {
                        self.startup_enabled = v;
                        self.startup_error = None;
                    }
                    Err(e) => self.startup_error = Some(e.to_string()),
                }
            }
        }
        ui.add_space(20.0);
        ui.separator();
        ui.add_space(12.0);
        section(
            ui,
            "Nhận thư & thông báo",
            "Áp dụng khi bấm Lưu tùy chọn nhận thư.",
        );
        ui.add_enabled_ui(self.settings.is_some(), |ui| {
            ui.checkbox(
                &mut self.edit.close_to_background,
                "Bấm X để ẩn vào khay hệ thống và tiếp tục nhận thư",
            );
            ui.checkbox(
                &mut self.edit.notifications,
                "Hiện thông báo khi có thư mới",
            );
            ui.horizontal(|ui| {
                let l = ui.label("Kiểm tra thư mỗi");
                ui.add(
                    egui::DragValue::new(&mut self.edit.poll_seconds)
                        .range(15..=900)
                        .suffix(" giây"),
                )
                .labelled_by(l.id);
            });
        });
        if self.settings.is_none() {
            muted(ui, "Kết nối tài khoản email để lưu các tùy chọn nhận thư.");
        }
        ui.add_space(8.0);
        if ui
            .add_enabled(
                self.settings.is_some(),
                egui::Button::new("Xem thử thông báo thư mới"),
            )
            .clicked()
        {
            let account = self
                .settings
                .as_ref()
                .map(|settings| settings.email.as_str())
                .unwrap_or_default();
            self.notifications.push(MailNotice::new(
                1,
                "RgMail",
                "Thông báo thư mới",
                account,
                None,
            ).with_preview("Thẻ hiển thị người gửi, tiêu đề và một phần nội dung. Bấm để mở thư hoặc bấm × để bỏ qua."));
            self.settings_notice = Some("Đang hiển thị thông báo mẫu ở góc màn hình.".into());
        }
    }

    fn save_account(&mut self) {
        self.edit.email = self.edit.email.trim().to_owned();
        self.edit.imap_host = self.edit.imap_host.trim().to_owned();
        self.edit.smtp_host = self.edit.smtp_host.trim().to_owned();
        match self.edit.save(&self.password) {
            Ok(()) => {
                self.settings = Some(self.edit.clone());
                self.folder = "INBOX".into();
                self.view_epoch = 0;
                self.folders = vec![Folder::inbox()];
                self.folder_cache.clear();
                self.quota = None;
                self.quota_notice = "Đang kiểm tra dung lượng…".into();
                self.selected_uids.clear();
                self.inbox_unread = 0;
                self.remote_images = false;
                self.revision += 1;
                self.tracker = NewMailTracker::default();
                self.notifications = Notifications::default();
                self.notification_target = None;
                self.snapshot = None;
                self.body = None;
                self.selected = None;
                self.busy = true;
                self.error = None;
                self.status = "Đang kết nối…".into();
                let _ = self.tx.send(Command::Configure(
                    self.revision,
                    self.edit.clone(),
                    self.folder.clone(),
                    self.view_epoch,
                ));
                self.settings_notice =
                    Some("Đã lưu tài khoản. Đang kiểm tra kết nối với máy chủ…".into());
                self.settings_error = None;
                self.password.zeroize();
            }
            Err(e) => self.settings_error = Some(format!("{e:#}")),
        }
    }

    fn save_preferences(&mut self) {
        let Some(mut config) = self.settings.clone() else {
            return;
        };
        let reconnect = config.poll_seconds != self.edit.poll_seconds;
        config.poll_seconds = self.edit.poll_seconds;
        config.notifications = self.edit.notifications;
        config.close_to_background = self.edit.close_to_background;
        match config.persist() {
            Ok(()) => {
                self.settings = Some(config.clone());
                if !config.notifications {
                    self.notifications = Notifications::default();
                }
                if reconnect {
                    self.revision += 1;
                    self.busy = true;
                    let _ = self.tx.send(Command::Configure(
                        self.revision,
                        config,
                        self.folder.clone(),
                        self.view_epoch,
                    ));
                }
                self.settings_notice = Some("Đã lưu tùy chọn nhận thư.".into());
                self.settings_error = None;
            }
            Err(e) => self.settings_error = Some(format!("{e:#}")),
        }
    }

    fn close_settings(&mut self, ctx: &egui::Context) {
        self.settings_open = false;
        self.password.zeroize();
        if let Some(id) = self.settings_opener {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    fn compose_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if !self.compose_open {
            return;
        }
        let mut open = true;
        let mut send = false;
        let mut attach = false;
        egui::Window::new("Soạn thư")
            .open(&mut open)
            .default_width(620.0)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("compose-fields")
                        .max_height((ctx.screen_rect().height() - 230.0).max(200.0))
                        .show(ui, |ui| {
                            input(
                                ui,
                                "Đến",
                                &mut self.draft.to,
                                "Địa chỉ email; ngăn cách nhiều địa chỉ bằng dấu ;",
                                false,
                            );
                            ui.columns(2, |columns| {
                                input(
                                    &mut columns[0],
                                    "Cc — Bản sao",
                                    &mut self.draft.cc,
                                    "cc@example.com",
                                    false,
                                );
                                input(
                                    &mut columns[1],
                                    "Bcc — Bản sao ẩn",
                                    &mut self.draft.bcc,
                                    "bcc@example.com",
                                    false,
                                );
                            });
                            muted(
                                ui,
                                "Ngăn cách địa chỉ bằng dấu ; hoặc , • Bcc được ẩn với người nhận.",
                            );
                            input(
                                ui,
                                "Tiêu đề",
                                &mut self.draft.subject,
                                "Thư này nói về điều gì?",
                                false,
                            );
                            let l = ui.label(RichText::new("Nội dung").strong());
                            egui::ScrollArea::vertical()
                                .max_height(180.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut self.draft.text)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(10)
                                            .margin(12.0),
                                    )
                                    .labelled_by(l.id);
                                });
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                attach = ui.button("Đính kèm tệp…").clicked();
                                let bytes: usize =
                                    self.draft.attachments.iter().map(|a| a.data.len()).sum();
                                muted(
                                    ui,
                                    &format!(
                                        "{} tệp • {:.2} / 18 MiB",
                                        self.draft.attachments.len(),
                                        bytes as f64 / 1048576.0
                                    ),
                                );
                            });
                            let mut remove = None;
                            for (index, attachment) in self.draft.attachments.iter().enumerate() {
                                ui.push_id(index, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .button("Gỡ")
                                            .on_hover_text(format!("Gỡ {}", attachment.name))
                                            .clicked()
                                        {
                                            remove = Some(index);
                                        }
                                        ui.add(
                                            egui::Label::new(format!(
                                                "{} ({:.1} KiB)",
                                                attachment.name,
                                                attachment.data.len() as f64 / 1024.0
                                            ))
                                            .wrap(),
                                        );
                                    });
                                });
                            }
                            if let Some(index) = remove {
                                self.draft.attachments.remove(index);
                            }
                        });
                    ui.separator();
                    send = ui.add_enabled(!self.preview, primary("Gửi thư")).clicked();
                    if self.preview {
                        muted(ui, "Chế độ xem thử — không gửi email.");
                    }
                });
                if self.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Đang xử lý…");
                    });
                }
                if let Some(e) = &self.error {
                    notice(ui, e, true);
                }
                muted(
                    ui,
                    "Gửi thư và tệp đính kèm; lưu bản sao vào thư mục Đã gửi.",
                );
            });
        if !open {
            self.compose_open = false;
        }
        if attach {
            match platform::outgoing_attachment_paths(frame)
                .and_then(|paths| crate::attachments::add_outgoing(&mut self.draft, &paths))
            {
                Ok(()) => self.error = None,
                Err(error) => self.error = Some(format!("Chưa đính kèm được tệp: {error:#}")),
            }
        }
        if send {
            self.command(Command::Send(self.draft.clone()));
        }
    }
}

fn quota_status(ui: &mut egui::Ui, quota: Option<crate::quota::StorageQuota>, notice: &str) {
    if let Some(quota) = quota {
        let color = if quota.fraction() >= 0.9 {
            ERROR
        } else {
            PRIMARY
        };
        ui.add(
            egui::ProgressBar::new(quota.fraction())
                .desired_width(ui.available_width())
                .desired_height(6.0)
                .fill(color),
        )
        .on_hover_text(quota.detail());
        ui.add(egui::Label::new(RichText::new(quota.summary()).size(12.0).color(MUTED)).wrap())
            .on_hover_text(quota.detail());
    } else {
        ui.add(egui::Label::new(RichText::new(notice).size(12.0).color(MUTED)).wrap());
    }
}

fn folder_tree(
    ui: &mut egui::Ui,
    folders: &[Folder],
    parent: Option<&str>,
    selected: &str,
    inbox_unread: usize,
    current_unread: usize,
    enabled: bool,
) -> Option<String> {
    let mut chosen = None;
    for folder in folders.iter().filter(|f| f.parent.as_deref() == parent) {
        let count = if folder.path == "INBOX" {
            inbox_unread
        } else if folder.path == selected {
            current_unread
        } else {
            0
        };
        let has_children = folders
            .iter()
            .any(|f| f.parent.as_deref() == Some(folder.path.as_str()));
        if has_children {
            let (_, header, body) =
                egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    ui.make_persistent_id(("folder-branch", &folder.path)),
                    true,
                )
                .show_header(ui, |ui| folder_item(ui, folder, selected, count, enabled))
                .body(|ui| {
                    folder_tree(
                        ui,
                        folders,
                        Some(&folder.path),
                        selected,
                        inbox_unread,
                        current_unread,
                        enabled,
                    )
                });
            if header.inner {
                chosen = Some(folder.path.clone());
            }
            if let Some(path) = body.and_then(|body| body.inner) {
                chosen = Some(path);
            }
        } else {
            let clicked = ui
                .horizontal(|ui| {
                    ui.add_space(ui.spacing().indent);
                    folder_item(ui, folder, selected, count, enabled)
                })
                .inner;
            if clicked {
                chosen = Some(folder.path.clone());
            }
        }
    }
    chosen
}

fn folder_item(
    ui: &mut egui::Ui,
    folder: &Folder,
    selected: &str,
    count: usize,
    enabled: bool,
) -> bool {
    let active = folder.path == selected;
    let enabled = enabled && folder.selectable;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(20.0), 32.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let drop_allowed =
        enabled && !active && !folder.trash && response.dnd_hover_payload::<DragMail>().is_some();
    if active || response.hovered() || drop_allowed {
        ui.painter().rect_filled(rect, 4.0, SELECTED);
    }
    if drop_allowed {
        ui.painter().rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(2.0_f32, PRIMARY),
            egui::StrokeKind::Inside,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
        if let Some(payload) = response.dnd_release_payload::<DragMail>() {
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    egui::Id::new("mail-move-drop"),
                    ((*payload).clone(), folder.path.clone()),
                )
            });
        }
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(2.0_f32, PRIMARY),
            egui::StrokeKind::Inside,
        );
    }
    let color = if active {
        PRIMARY
    } else if folder.selectable {
        TEXT
    } else {
        MUTED
    };
    let left = rect.min + egui::vec2(8.0, 8.0);
    let points = [
        (0.0, 2.0),
        (5.0, 2.0),
        (7.0, 5.0),
        (16.0, 5.0),
        (16.0, 14.0),
        (0.0, 14.0),
    ]
    .map(|(x, y)| left + egui::vec2(x, y));
    ui.painter().add(egui::Shape::closed_line(
        points.to_vec(),
        egui::Stroke::new(1.3_f32, color),
    ));
    let label = if count > 0 {
        format!("{} ({count})", folder.name)
    } else {
        folder.name.clone()
    };
    let mut job = egui::text::LayoutJob::simple(
        label.clone(),
        egui::FontId::proportional(14.0),
        color,
        (rect.width() - 36.0).max(8.0),
    );
    job.wrap.max_rows = 1;
    let galley = ui.painter().layout_job(job);
    let position = egui::pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0);
    ui.painter()
        .with_clip_rect(rect)
        .galley(position, galley, color);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, &label)
    });
    response.clicked()
}

fn mail_row(ui: &mut egui::Ui, h: &Header, selected: bool, enabled: bool) -> egui::Response {
    let name = sender_name(&h.from);
    let width = (ui.available_width() - 26.0).max(60.0);
    let fill = if selected { SELECTED } else { Color32::WHITE };
    let frame = egui::Frame::new()
        .fill(fill)
        .corner_radius(4)
        .inner_margin(8.0)
        .stroke(egui::Stroke::NONE)
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(width, 72.0));
            ui.set_max_width(width);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().interact_size.y = 18.0;
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&name).size(15.0).strong()).truncate());
                });
                ui.add(
                    egui::Label::new(RichText::new(&h.subject).size(15.0).color(if h.unread {
                        TEXT
                    } else {
                        MUTED
                    }))
                    .truncate(),
                );
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(crate::dates::compact(&h.date))
                            .small()
                            .color(MUTED),
                    );
                    if h.unread {
                        ui.label(RichText::new("Chưa đọc").small().color(PRIMARY));
                    }
                });
            });
        });
    if selected {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                frame.response.rect.left_top(),
                egui::vec2(3.0, frame.response.rect.height()),
            ),
            0.0,
            PRIMARY,
        );
    }
    ui.painter().hline(
        frame.response.rect.x_range(),
        frame.response.rect.bottom(),
        egui::Stroke::new(1.0_f32, BORDER),
    );
    let r = ui.interact(
        frame.response.rect,
        frame.response.id.with(h.uid),
        if enabled {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::hover()
        },
    );
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            enabled,
            selected,
            format!(
                "{}; {}; {}",
                name,
                h.subject,
                if h.unread {
                    "Chưa đọc"
                } else {
                    "Đã đọc"
                }
            ),
        )
    });
    if r.hovered() || r.has_focus() {
        ui.painter().rect_stroke(
            r.rect,
            8.0,
            egui::Stroke::new(if r.has_focus() { 2.0_f32 } else { 1.0_f32 }, PRIMARY),
            egui::StrokeKind::Inside,
        );
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn sender_name(from: &str) -> String {
    mailparse::addrparse(from)
        .ok()
        .and_then(|list| {
            list.iter().find_map(|a| match a {
                mailparse::MailAddr::Single(info) => Some(
                    info.display_name
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| info.addr.clone()),
                ),
                _ => None,
            })
        })
        .unwrap_or_else(|| from.into())
}

fn preview_html(subject: &str) -> String {
    html_mail::sanitize(
        r#"<style>.email-title{color:#b91c1c;font-size:23px;font-weight:bold}.note{color:#1d4ed8}table{border-collapse:collapse;width:100%}td,th{border:1px solid #cbd5e1;padding:10px;text-align:left}th{background:#eaf1ff}</style>
    <p class="email-title">PREVIEW_SUBJECT</p><p>Chào bạn,</p><p>Đây là email minh họa với <b>chữ đậm</b>, <i>chữ nghiêng</i>, <u>gạch chân</u> và <span style="color:#15803d">nội dung màu xanh</span>.</p>
    <p class="note">Nội dung giữ màu chữ, căn lề và bảng biểu của email HTML.</p><table><tr><th>Công việc</th><th>Thời gian</th></tr><tr><td>Họp nhóm</td><td>09:00 – 10:00</td></tr><tr><td>Rà soát tài liệu</td><td>14:00 – 15:00</td></tr></table><ol><li>Chuẩn bị tài liệu.</li><li>Kiểm tra thông tin trước buổi họp.</li></ol><p style="text-align:right;color:#64748b">Đội ngũ RgMail</p>"#.replace("PREVIEW_SUBJECT", subject).as_str(),
    )
}

fn preview_snapshot() -> Snapshot {
    let headers = [
        (105, "Mai Nguyễn <mai@example.com>", "Kế hoạch cho tuần làm việc mới", true),
        (104, "Đội ngũ sản phẩm <team@example.com>", "Cập nhật thiết kế — một trải nghiệm email đơn giản hơn", true),
        (103, "Lịch công việc <calendar@example.com>", "Nhắc lịch: họp nhóm lúc 09:00 ngày mai", false),
        (102, "Phòng nhân sự <hr@example.com>", "Thông báo nội bộ và hướng dẫn mới dành cho toàn thể nhân viên", false),
        (101, "Một người gửi với tên hiển thị rất dài để kiểm tra giao diện <long-address@example.com>", "Tiêu đề rất dài để kiểm tra khả năng hiển thị và xem đầy đủ nội dung khi rê chuột hoặc dùng bàn phím", false),
    ].into_iter().map(|(uid, from, subject, unread)| Header { uid, from: from.into(), subject: subject.into(), date: "Wed, 02 Dec 2026 09:00:00 +0700".into(), unread }).collect();
    Snapshot {
        folder: "INBOX".into(),
        headers,
        unread: 2,
        total: 5,
        validity: 1,
        next_uid: 106,
        unseen_uids: vec![104, 105],
    }
}

impl eframe::App for MailApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if !self.shell_attempted {
            self.shell_attempted = true;
            match platform::Shell::new(frame, ctx) {
                Ok(shell) => self.shell = Some(shell),
                Err(e) => self.shell_error = Some(format!("{e:#}")),
            }
        }
        if self.background_pending {
            self.background_pending = false;
            if let Some(shell) = &self.shell {
                if let Err(error) = shell.start_background() {
                    self.shell_error = Some(error.to_string());
                }
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
        self.html_rect = None;
        self.receive();
        self.start_pending_read();
        self.updater.tick(ctx, !self.preview);
        if !self.preview {
            if let Some(update) = &self.updater.available {
                if self.announced_update.as_deref() != Some(&update.version) {
                    self.notifications.push(MailNotice::new(1, "Có phiên bản mới", &format!("RgMail {}", update.version), "Cập nhật ứng dụng", None)
                        .with_preview("Bấm để xem và cập nhật. Ứng dụng chỉ khởi động lại khi không còn thư đang soạn.").for_update());
                    self.announced_update = Some(update.version.clone());
                }
            }
        }
        if self.updater.ready()
            && !self.busy
            && !self.compose_open
            && self.draft.is_empty()
            && self.download_result.is_none()
        {
            match self.updater.install() {
                Ok(()) => {
                    self.exiting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(error) => self.updater.notice = format!("Chưa cài được cập nhật: {error:#}"),
            }
        }
        if let Some(result) = self
            .download_result
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.download_result = None;
            match result {
                Ok((path, open)) => {
                    self.status = format!("Đã lưu tệp: {}", path.display());
                    if open && !self.preview {
                        if let Err(error) = platform::open_attachment(&path) {
                            self.error = Some(format!(
                                "Đã tải tệp nhưng chưa mở được: {error:#}. Tệp: {}",
                                path.display()
                            ));
                        }
                    }
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(shell) = &mut self.shell {
            let count = if self.preview { 0 } else { self.inbox_unread };
            match shell.update(count) {
                Ok(()) => self.shell_error = None,
                Err(e) => self.shell_error = Some(e.to_string()),
            }
        }
        let actions = platform::actions();
        if actions.show || actions.check_update {
            if let Some(shell) = &self.shell {
                shell.restore();
            }
        }
        if actions.check_update {
            self.check_update_from_tray(ctx);
        }
        if actions.sync && self.settings.is_some() {
            self.command(Command::Refresh);
        }
        if actions.exit {
            self.exiting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let position = self.shell.as_ref().and_then(|shell| {
            shell.notification_position(ctx.pixels_per_point(), self.notifications.size(ctx))
        });
        match self.notifications.show(ctx, position) {
            Some(NoticeAction::Open(target)) => {
                if let Some(shell) = &self.shell {
                    shell.restore();
                }
                self.notification_target = Some(target);
            }
            Some(NoticeAction::OpenUpdate) => {
                if let Some(shell) = &self.shell {
                    shell.restore();
                }
                self.open_settings(egui::Id::new("update-notification"));
                self.settings_tab = SettingsTab::Application;
            }
            _ => {}
        }
        self.follow_notification();
        if ctx.input(|i| i.viewport().close_requested())
            && !self.exiting
            && (!self.preview || std::env::args().any(|arg| arg == "--preview-tray"))
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.close_to_background)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if let Some(shell) = &self.shell {
                shell.hide_to_tray();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
        if self.shell.as_ref().is_some_and(|shell| shell.hidden()) {
            let _ = self.viewer.sync(ctx, frame, None);
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(Color32::WHITE)
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let color = if self.error.is_some() {
                        ERROR
                    } else if self.snapshot.is_some() {
                        SUCCESS
                    } else {
                        MUTED
                    };
                    ui.label(RichText::new(&self.status).small().color(color));
                    if let Some(update) = &self.updater.available {
                        let response = ui.button(format!("Có bản mới {}", update.version));
                        if response.clicked() {
                            self.open_settings(response.id);
                            self.settings_tab = SettingsTab::Application;
                        }
                    }
                    if let Some(last) = self.last_sync {
                        muted(
                            ui,
                            &format!(
                                "Đồng bộ {} giây trước",
                                last.elapsed().unwrap_or_default().as_secs()
                            ),
                        );
                    }
                });
            });
        let compact = ctx.screen_rect().width() < 1040.0;
        self.sidebar(ctx, compact);
        if compact && self.selected.is_none() {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(Color32::WHITE).inner_margin(20.0))
                .show(ctx, |ui| {
                    if let Some(e) = &self.error {
                        notice(ui, e, true);
                        ui.add_space(12.0);
                    }
                    self.inbox_content(ui);
                });
        } else {
            if !compact {
                egui::SidePanel::left("inbox")
                    .default_width(320.0)
                    .width_range(280.0..=420.0)
                    .resizable(true)
                    .frame(egui::Frame::new().fill(Color32::WHITE).inner_margin(12.0))
                    .show(ctx, |ui| self.inbox_content(ui));
            }
            self.reader(ctx, compact);
        }
        self.compose_window(ctx, frame);
        self.settings_window(ctx);
        self.delete_dialog(ctx);
        let hidden = self.settings_open
            || self.compose_open
            || self.delete_confirmation.is_some()
            || self.save_attachment.is_some()
            || ctx.memory(|memory| memory.any_popup_open());
        let target = if hidden {
            None
        } else {
            self.html_rect.and_then(|rect| {
                self.body.as_ref().and_then(|body| {
                    body.html.as_deref().map(|html| {
                        (
                            rect,
                            ctx.pixels_per_point(),
                            (
                                self.revision,
                                self.view_epoch,
                                body.uid,
                                self.remote_images,
                                self.readable_font,
                            ),
                            html,
                        )
                    })
                })
            })
        };
        if self.viewer.sync(ctx, frame, target).is_err() {
            ctx.request_repaint();
        }
        self.download_attachment(ctx, frame);
        ctx.request_repaint_after(Duration::from_secs(5));
    }
}
impl Drop for MailApp {
    fn drop(&mut self) {
        self.update_token.zeroize();
        self.password.zeroize();
    }
}
