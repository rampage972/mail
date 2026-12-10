//! Compact, non-activating mail cards with a bounded, read-only content excerpt.
use eframe::egui::{self, Color32, RichText};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub const SIZE: egui::Vec2 = egui::vec2(344.0, 102.0);
const LIFETIME: Duration = Duration::from_secs(8);
fn popup_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("rgmail-new-mail")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MessageTarget {
    pub uid: u32,
    pub validity: u32,
}

#[derive(Clone, Debug)]
pub struct MailNotice {
    pub count: usize,
    pub sender: String,
    pub subject: String,
    pub preview: String,
    pub account: String,
    pub target: Option<MessageTarget>,
    pub update: bool,
}

impl MailNotice {
    pub fn new(
        count: usize,
        sender: &str,
        subject: &str,
        account: &str,
        target: Option<MessageTarget>,
    ) -> Self {
        let clean = |text: &str, limit| {
            crate::mail::display_text(&text.split_whitespace().collect::<Vec<_>>().join(" "))
                .chars()
                .take(limit)
                .collect()
        };
        Self {
            count,
            sender: clean(sender, 100),
            subject: clean(subject, 180),
            preview: String::new(),
            account: clean(account, 100),
            target,
            update: false,
        }
    }

    pub fn with_preview(mut self, preview: &str) -> Self {
        let text = preview.split_whitespace().collect::<Vec<_>>().join(" ");
        self.preview = crate::mail::display_text(&text).chars().take(220).collect();
        if text.chars().count() > 220 {
            self.preview.push('…');
        }
        self
    }

    pub fn for_update(mut self) -> Self {
        self.update = true;
        self
    }

    fn title(&self) -> String {
        if self.count > 1 {
            format!("{} thư mới · {}", self.count, self.sender)
        } else {
            self.sender.clone()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoticeAction {
    Open(Option<MessageTarget>),
    Dismiss,
    OpenUpdate,
}

struct PopupState {
    notice: MailNotice,
    deadline: Instant,
    action: Option<NoticeAction>,
}

#[derive(Default)]
pub struct Notifications {
    current: Option<Arc<Mutex<PopupState>>>,
}

impl Notifications {
    pub fn size(&self, ctx: &egui::Context) -> egui::Vec2 {
        self.current
            .as_ref()
            .map(|current| card_size(ctx, &current.lock().unwrap().notice))
            .unwrap_or(SIZE)
    }
    pub fn push(&mut self, mut notice: MailNotice) {
        if let Some(current) = &self.current {
            let state = current.lock().unwrap();
            if state.action.is_none()
                && state.deadline > Instant::now()
                && state.notice.account == notice.account
                && !state.notice.update
                && !notice.update
            {
                notice.count = notice.count.saturating_add(state.notice.count);
            }
        }
        self.current = Some(Arc::new(Mutex::new(PopupState {
            notice,
            deadline: Instant::now() + LIFETIME,
            action: None,
        })));
    }

    pub fn clear(&mut self, ctx: &egui::Context) {
        if self.current.take().is_some() {
            ctx.send_viewport_cmd_to(popup_id(), egui::ViewportCommand::Close);
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        position: Option<egui::Pos2>,
    ) -> Option<NoticeAction> {
        let current = self.current.as_ref()?.clone();
        let finished = {
            let state = current.lock().unwrap();
            state
                .action
                .or_else(|| (Instant::now() >= state.deadline).then_some(NoticeAction::Dismiss))
        };
        if let Some(action) = finished {
            self.clear(ctx);
            return Some(action);
        }
        let size = self.size(ctx);
        ctx.show_viewport_deferred(popup_id(), builder(position, size), move |ctx, _class| {
            let mut state = current.lock().unwrap();
            let now = Instant::now();
            let hovered = ctx.input(|input| input.pointer.hover_pos().is_some());
            if hovered {
                state.deadline = now + LIFETIME;
            }
            if now >= state.deadline || ctx.input(|input| input.viewport().close_requested()) {
                state.action = Some(NoticeAction::Dismiss);
            } else if let Some(action) = card(ctx, &state.notice) {
                state.action = Some(action);
            }
            if state.action.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        });
        None
    }
}

fn builder(position: Option<egui::Pos2>, size: egui::Vec2) -> egui::ViewportBuilder {
    let mut builder = egui::ViewportBuilder::default()
        .with_title("RgMail — Thư mới")
        .with_inner_size(size)
        .with_resizable(false)
        .with_decorations(false)
        .with_taskbar(false)
        .with_active(false)
        .with_always_on_top();
    if let Some(position) = position {
        builder = builder.with_position(position);
    }
    builder
}

fn text_job(text: &str, size: f32, rows: usize, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple(
        text.into(),
        egui::FontId::proportional(size),
        color,
        SIZE.x - 96.0,
    );
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    job
}

fn card_size(ctx: &egui::Context, notice: &MailNotice) -> egui::Vec2 {
    let height = ctx.fonts(|fonts| {
        let title = fonts
            .layout_job(text_job(&notice.title(), 15.0, 1, Color32::WHITE))
            .size()
            .y;
        let subject = fonts
            .layout_job(text_job(&notice.subject, 14.0, 1, Color32::WHITE))
            .size()
            .y;
        let preview = if notice.preview.is_empty() {
            0.0
        } else {
            4.0 + fonts
                .layout_job(text_job(&notice.preview, 13.0, 2, Color32::WHITE))
                .size()
                .y
        };
        (title + 4.0 + subject + preview).max(36.0) + 20.0
    });
    egui::vec2(SIZE.x, height.ceil())
}

fn card(ctx: &egui::Context, notice: &MailNotice) -> Option<NoticeAction> {
    let mut dismissed = false;
    let frame = egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(Color32::from_rgb(35, 43, 52))
                .inner_margin(10.0)
                .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(65, 77, 91))),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
            ui.horizontal_top(|ui| {
                let text_width = (ui.available_width() - 76.0).max(80.0);
                let (avatar, _) =
                    ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(avatar.center(), 18.0, Color32::from_rgb(55, 101, 194));
                let initials: String = notice
                    .sender
                    .split_whitespace()
                    .filter_map(|word| word.chars().next())
                    .take(2)
                    .flat_map(char::to_uppercase)
                    .collect();
                ui.painter().text(
                    avatar.center(),
                    egui::Align2::CENTER_CENTER,
                    initials,
                    egui::FontId::proportional(17.0),
                    Color32::WHITE,
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(text_width, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(text_width);
                        ui.add(
                            egui::Label::new(
                                RichText::new(notice.title())
                                    .size(15.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .truncate()
                            .selectable(false),
                        );
                        ui.add(
                            egui::Label::new(text_job(
                                &notice.subject,
                                14.0,
                                1,
                                Color32::from_rgb(226, 232, 240),
                            ))
                            .selectable(false),
                        );
                        if !notice.preview.is_empty() {
                            ui.add(
                                egui::Label::new(text_job(
                                    &notice.preview,
                                    13.0,
                                    2,
                                    Color32::from_rgb(160, 176, 196),
                                ))
                                .selectable(false),
                            );
                        }
                    },
                );
                let (close_rect, close) =
                    ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                if close.hovered() || close.has_focus() {
                    ui.painter()
                        .rect_filled(close_rect, 4.0, Color32::from_rgb(65, 77, 91));
                }
                ui.painter().text(
                    close_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "×",
                    egui::FontId::proportional(20.0),
                    Color32::from_rgb(195, 206, 220),
                );
                close.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Đóng thông báo")
                });
                dismissed = close.clicked()
                    || ui.input(|input| {
                        input.pointer.primary_clicked()
                            && input
                                .pointer
                                .interact_pos()
                                .is_some_and(|position| close.rect.contains(position))
                    });
            });
            let open = ui.interact(
                ui.max_rect(),
                ui.id().with("open-new-mail"),
                egui::Sense::click(),
            );
            open.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Mở thư mới")
            });
            let screen = ctx.screen_rect();
            let pointer_click = ui.input(|input| {
                input.pointer.primary_clicked()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|position| screen.contains(position))
            });
            open.on_hover_text(format!("RgMail · {}", notice.account))
                .clicked()
                || pointer_click
        });
    if dismissed {
        Some(NoticeAction::Dismiss)
    } else if frame.inner {
        Some(if notice.update {
            NoticeAction::OpenUpdate
        } else {
            NoticeAction::Open(notice.target)
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_arrivals_merge_count_but_keep_latest_sender_subject_and_target() {
        let mut notifications = Notifications::default();
        notifications.push(MailNotice::new(2, "First", "Old", "test@example.com", None));
        let target = Some(MessageTarget {
            uid: 55,
            validity: 9,
        });
        notifications.push(MailNotice::new(
            1,
            "Mai Nguyễn",
            "Báo cáo tháng 12",
            "test@example.com",
            target,
        ));
        let state = notifications.current.as_ref().unwrap().lock().unwrap();
        assert_eq!(state.notice.count, 3);
        assert!(state.notice.title().starts_with("3 thư mới"));
        assert_eq!(state.notice.subject, "Báo cáo tháng 12");
        assert_eq!(state.notice.target, target);
    }

    #[test]
    fn popup_does_not_activate_or_create_a_taskbar_button() {
        let builder = builder(Some(egui::pos2(100.0, 200.0)), SIZE);
        assert_eq!(builder.active, Some(false));
        assert_eq!(builder.taskbar, Some(false));
        assert_eq!(builder.decorations, Some(false));
        assert_eq!(builder.resizable, Some(false));
    }

    #[test]
    fn notification_text_is_bounded_and_has_no_control_lines() {
        let notice = MailNotice::new(
            1,
            "Mai\r\nNguyễn",
            &"Long subject ".repeat(100),
            "test@example.com",
            None,
        );
        assert_eq!(notice.sender, "Mai Nguyễn");
        assert!(notice.subject.chars().count() <= 180);
    }

    #[test]
    fn card_click_opens_message_and_close_button_only_dismisses() {
        let target = Some(MessageTarget {
            uid: 105,
            validity: 1,
        });
        for (point, expected) in [
            (egui::pos2(100.0, 50.0), NoticeAction::Open(target)),
            (egui::pos2(322.0, 22.0), NoticeAction::Dismiss),
            (egui::pos2(100.0, 50.0), NoticeAction::OpenUpdate),
        ] {
            let ctx = egui::Context::default();
            crate::ui::setup(&ctx);
            let mut notice = MailNotice::new(
                1,
                "Mai Nguyễn",
                "Báo cáo tháng 12",
                "test@example.com",
                target,
            );
            if expected == NoticeAction::OpenUpdate {
                notice = notice.for_update();
            }
            let frame = |events| {
                let mut action = None;
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        action = card(ctx, &notice);
                    },
                );
                action
            };
            frame(vec![]);
            frame(vec![egui::Event::PointerMoved(point)]);
            frame(vec![egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            assert_eq!(
                frame(vec![egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE
                }]),
                Some(expected)
            );
        }
    }

    #[test]
    fn long_notification_stays_inside_the_compact_card() {
        let ctx = egui::Context::default();
        crate::ui::setup(&ctx);
        let notice = MailNotice::new(
            20,
            &"Long sender ".repeat(20),
            &"Long subject ".repeat(50),
            "test@example.com",
            None,
        )
        .with_preview(&"Preview content that should wrap and end in an ellipsis. ".repeat(10));
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                ..Default::default()
            },
            |ctx| {
                card(ctx, &notice);
            },
        );
        for shape in output.shapes {
            if let egui::epaint::Shape::Text(text) = shape.shape {
                assert!(text.pos.x >= 0.0 && text.pos.x + text.galley.size().x <= SIZE.x);
                assert!(text.pos.y >= 0.0 && text.pos.y + text.galley.size().y <= SIZE.y);
            }
        }
    }

    #[test]
    fn notification_height_follows_content_without_a_fixed_bottom_gap() {
        let ctx = egui::Context::default();
        crate::ui::setup(&ctx);
        let short = MailNotice::new(1, "Mai Nguyễn", "Mail", "test@example.com", None);
        let long = short
            .clone()
            .with_preview(&"Nội dung dài cần rút gọn với dấu ba chấm. ".repeat(20));
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            assert!(card_size(ctx, &short).y < card_size(ctx, &long).y);
            assert!(card_size(ctx, &long).y <= SIZE.y);
            let galley = ctx
                .fonts(|fonts| fonts.layout_job(text_job(&long.preview, 13.0, 2, Color32::WHITE)));
            assert!(galley.rows.len() <= 2);
            assert!(galley.elided);
        });
    }
}
