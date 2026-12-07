use crate::{
    config::Settings,
    html_mail,
    mail::{Attachment, Body, Draft, Folder, Header, Snapshot},
    platform, startup,
    ui::{self, *},
    updater,
    worker::{self, Command, Event, NewMailTracker},
};
use eframe::egui::{self, Color32, RichText};
use std::{
    collections::BTreeSet,
    sync::mpsc::{Receiver, Sender},
    time::{Duration, SystemTime},
};
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq)]
enum SettingsTab {
    Account,
    Application,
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
    tracker: NewMailTracker,
    body: Option<Body>,
    selected: Option<u32>,
    busy: bool,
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
    viewer: html_mail::Viewer,
    html_rect: Option<egui::Rect>,
    formatted: bool,
    remote_images: bool,
    readable_font: bool,
    save_attachment: Option<usize>,
    download_result: Option<Receiver<Result<std::path::PathBuf, String>>>,
    delete_confirmation: Option<Command>,
    logo: egui::TextureHandle,
}

impl MailApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        ui::setup(&cc.egui_ctx);
        let logo = cc.egui_ctx.load_texture(
            "rgmail-logo",
            egui::ColorImage::from_rgba_unmultiplied([96, 96], &crate::branding::rgba(96)),
            egui::TextureOptions::LINEAR,
        );
        let preview = std::env::args().any(|a| a.starts_with("--preview"));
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
            busy: settings.is_some() && !preview,
            background_pending: settings.is_some() && std::env::args().any(|a| a == "--background"),
            settings,
            password: String::new(),
            tx,
            rx,
            revision: 1,
            snapshot: None,
            tracker: NewMailTracker::default(),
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
            viewer: html_mail::Viewer::default(),
            html_rect: None,
            formatted: true,
            remote_images: false,
            readable_font: true,
            save_attachment: None,
            download_result: None,
            delete_confirmation: None,
            logo,
        };
        if preview {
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
                self.snapshot = Some(snapshot);
            }
            Command::Read { uid, .. } => {
                if let Some(h) = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.headers.iter().find(|h| h.uid == uid))
                {
                    self.body = Some(Body { uid, from: h.from.clone(), to: "hello@example.com".into(), subject: h.subject.clone(), date: h.date.clone(),
                        text: "Chào bạn,\n\nĐây là nội dung minh họa để kiểm tra giao diện RgMail. Không có kết nối tới máy chủ và không có email nào được gửi.\n\nThông tin chính được trình bày rõ ràng, có khoảng cách giữa các đoạn và dễ đọc trên nhiều kích thước cửa sổ.\n\nĐội ngũ RgMail".into(), html: Some(preview_html()), attachments: vec![Attachment { name: "Ke-hoach.csv".into(), data: "Công việc,Thời gian\r\nHọp nhóm,09:00\r\n".as_bytes().to_vec() }] });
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
        self.status = if permanent {
            format!("Đã xoá vĩnh viễn {} thư", uids.len())
        } else {
            format!("Đã chuyển {} thư vào Thùng rác", uids.len())
        };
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
        let Some(index) = self.save_attachment.take() else {
            return;
        };
        let Some(attachment) = self
            .body
            .as_ref()
            .and_then(|body| body.attachments.get(index))
        else {
            return;
        };
        match platform::attachment_destination(frame, &attachment.name) {
            Ok(Some(path)) => {
                let data = attachment.data.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                self.download_result = Some(rx);
                let repaint = ctx.clone();
                self.status = "Đang lưu tệp đính kèm…".into();
                std::thread::spawn(move || {
                    let result = std::fs::write(&path, data)
                        .map(|()| path)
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
        self.view_epoch += 1;
        self.folder = folder.clone();
        self.selected = None;
        self.body = None;
        self.snapshot = None;
        self.selected_uids.clear();
        self.query.clear();
        self.unread_only = false;
        self.remote_images = false;
        self.command(Command::SelectFolder {
            folder,
            view: self.view_epoch,
        });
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

    fn receive(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Inbox(rev, inbox) if rev == self.revision => {
                    self.inbox_unread = inbox.unread;
                    let count = self.tracker.observe(&inbox);
                    if count > 0 && self.settings.as_ref().is_some_and(|s| s.notifications) {
                        if let Some(shell) = &self.shell {
                            if let Err(e) = shell.notify(
                                "RgMail — Có thư mới",
                                &format!(
                                    "{count} thư mới. Tổng cộng {} thư chưa đọc trong Inbox.",
                                    inbox.unread
                                ),
                            ) {
                                self.shell_error = Some(e.to_string());
                            }
                        }
                    }
                }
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
                    self.snapshot = Some(snapshot);
                    self.busy = false;
                    self.error = None;
                    self.status = format!("Đã cập nhật {}", self.folder_name());
                    self.last_sync = Some(SystemTime::now());
                    if self.settings_open && self.settings_tab == SettingsTab::Account {
                        self.settings_notice =
                            Some("Đã kết nối. Hộp thư của bạn đã sẵn sàng.".into());
                        self.settings_error = None;
                    }
                }
                Event::Body(rev, view, body) if rev == self.revision && view == self.view_epoch => {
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
                    self.deleted(&uids, permanent);
                }
                Event::Sent(rev) if rev == self.revision => {
                    self.busy = false;
                    self.compose_open = false;
                    self.draft = Draft::default();
                    self.status = "Đã gửi thư".into();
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

    fn sidebar(&mut self, ctx: &egui::Context, compact: bool) {
        egui::SidePanel::left("sidebar")
            .exact_width(if compact { 176.0 } else { 208.0 })
            .resizable(false)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(16.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(28.0, 28.0)));
                    ui.label(RichText::new("RgMail").size(20.0).strong());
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
                let height = (ui.available_height() - 162.0).max(80.0);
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
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if ui
                        .add_sized(
                            [ui.available_width(), 36.0],
                            egui::Button::new("Thoát ứng dụng").frame(false),
                        )
                        .clicked()
                    {
                        self.exiting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    let r = ui.add_sized(
                        [ui.available_width(), 36.0],
                        egui::Button::new("Cài đặt ứng dụng").frame(false),
                    );
                    if r.clicked() {
                        self.open_settings(r.id);
                    }
                    ui.separator();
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
                ui.label(RichText::new(format!("{} đã chọn", self.selected_uids.len())).small());
                if ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new("Đánh dấu đã đọc").frame(false),
                    )
                    .clicked()
                {
                    self.mark_read(false);
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Xoá").frame(false))
                    .clicked()
                {
                    self.request_delete(self.selected_uids.iter().copied().collect());
                }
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
                            mail_row(ui, header, self.selected == Some(header.uid), !self.busy)
                        })
                        .inner;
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
                                    self.save_attachment = Some(index);
                                }
                                muted(ui, &format!("{} KB", attachment.data.len().div_ceil(1024)));
                                ui.add(egui::Label::new(RichText::new(&attachment.name).small()).truncate());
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
                self.draft=Draft{to,subject,text:String::new()}; self.compose_open=true;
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
                "Đã tự điền IMAP email.vnpt.vn:993 và SMTP smtp.vnpt.vn:587 (STARTTLS).".into(),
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
                let idle = !self.busy && !self.compose_open && self.draft.to.is_empty() && self.draft.subject.is_empty() && self.draft.text.is_empty() && self.download_result.is_none();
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
                "Bấm X để thu nhỏ và tiếp tục nhận thư",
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
                self.shell.is_some() && !self.preview,
                egui::Button::new("Thử thông báo Windows"),
            )
            .clicked()
        {
            match self.shell.as_ref().unwrap().notify(
                "RgMail",
                "Thông báo thử từ RgMail. Thư mới sẽ xuất hiện tại đây.",
            ) {
                Ok(()) => {
                    self.settings_notice = Some("Đã gửi thông báo thử tới Windows.".into());
                    self.settings_error = None;
                }
                Err(e) => self.settings_error = Some(e.to_string()),
            }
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
                self.selected_uids.clear();
                self.inbox_unread = 0;
                self.remote_images = false;
                self.revision += 1;
                self.tracker = NewMailTracker::default();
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

    fn compose_window(&mut self, ctx: &egui::Context) {
        if !self.compose_open {
            return;
        }
        let mut open = true;
        let mut send = false;
        egui::Window::new("Soạn thư")
            .open(&mut open)
            .default_width(620.0)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    input(
                        ui,
                        "Đến",
                        &mut self.draft.to,
                        "Địa chỉ email; ngăn cách nhiều địa chỉ bằng dấu ;",
                        false,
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
                        .max_height((ctx.screen_rect().height() - 340.0).max(120.0))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.draft.text)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(10)
                                    .margin(12.0),
                            )
                            .labelled_by(l.id);
                        });
                    send = ui.add_enabled(!self.preview, primary("Gửi thư")).clicked();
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
                    "Gửi thư văn bản. Bản này chưa gửi tệp đính kèm hoặc tự lưu vào Sent.",
                );
            });
        if !open {
            self.compose_open = false;
        }
        if send {
            self.command(Command::Send(self.draft.clone()));
        }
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
    if active || response.hovered() {
        ui.painter().rect_filled(rect, 4.0, SELECTED);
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
            egui::Sense::click()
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

fn preview_html() -> String {
    html_mail::sanitize(
        r#"<style>.email-title{color:#b91c1c;font-size:23px;font-weight:bold}.note{color:#1d4ed8}table{border-collapse:collapse;width:100%}td,th{border:1px solid #cbd5e1;padding:10px;text-align:left}th{background:#eaf1ff}</style>
    <p class="email-title">Kế hoạch cho tuần làm việc mới</p><p>Chào bạn,</p><p>Đây là email minh họa với <b>chữ đậm</b>, <i>chữ nghiêng</i>, <u>gạch chân</u> và <span style="color:#15803d">nội dung màu xanh</span>.</p>
    <p class="note">Nội dung giữ màu chữ, căn lề và bảng biểu của email HTML.</p><table><tr><th>Công việc</th><th>Thời gian</th></tr><tr><td>Họp nhóm</td><td>09:00 – 10:00</td></tr><tr><td>Rà soát tài liệu</td><td>14:00 – 15:00</td></tr></table><ol><li>Chuẩn bị tài liệu.</li><li>Kiểm tra thông tin trước buổi họp.</li></ol><p style="text-align:right;color:#64748b">Đội ngũ RgMail</p>"#,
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
                if let Err(error) = shell.start_minimized() {
                    self.shell_error = Some(error.to_string());
                }
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
        self.html_rect = None;
        self.receive();
        self.updater.tick(ctx, !self.preview);
        if self.updater.ready()
            && !self.busy
            && !self.compose_open
            && self.draft.to.is_empty()
            && self.draft.subject.is_empty()
            && self.draft.text.is_empty()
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
                Ok(path) => self.status = format!("Đã lưu tệp: {}", path.display()),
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
        let (show, sync, exit) = platform::actions();
        if show {
            if let Some(shell) = &self.shell {
                shell.restore();
            }
        }
        if sync && self.settings.is_some() {
            self.command(Command::Refresh);
        }
        if exit {
            self.exiting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.exiting
            && !self.preview
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.close_to_background)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if let Some(shell) = &self.shell {
                shell.minimize();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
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
        self.compose_window(ctx);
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
        if self.viewer.sync(frame, target).is_err() {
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
