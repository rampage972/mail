use eframe::egui::{self, Color32, RichText, Stroke};

pub const PRIMARY: Color32 = Color32::from_rgb(36, 83, 191);
pub const TEXT: Color32 = Color32::from_rgb(30, 38, 51);
pub const MUTED: Color32 = Color32::from_rgb(91, 102, 119);
pub const BACKGROUND: Color32 = Color32::from_rgb(248, 249, 251);
pub const SIDEBAR: Color32 = Color32::from_rgb(246, 247, 249);
pub const SELECTED: Color32 = Color32::from_rgb(228, 237, 255);
pub const BORDER: Color32 = Color32::from_rgb(211, 220, 232);
pub const ERROR: Color32 = Color32::from_rgb(163, 35, 53);
pub const ERROR_BG: Color32 = Color32::from_rgb(255, 239, 241);
pub const SUCCESS: Color32 = Color32::from_rgb(28, 112, 80);

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
        fonts
            .font_data
            .insert("Segoe UI".into(), egui::FontData::from_owned(bytes).into());
        fonts
            .families
            .get_mut(&egui::FontFamily::Proportional)
            .unwrap()
            .insert(0, "Segoe UI".into());
    }
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.panel_fill = Color32::WHITE;
    style.visuals.window_fill = Color32::WHITE;
    style.visuals.extreme_bg_color = Color32::WHITE;
    style.visuals.faint_bg_color = BACKGROUND;
    style.visuals.selection.bg_fill = SELECTED;
    style.visuals.selection.stroke = Stroke::new(2.0_f32, PRIMARY);
    style.visuals.widgets.inactive.bg_fill = BACKGROUND;
    style.visuals.widgets.inactive.weak_bg_fill = BACKGROUND;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.hovered.bg_fill = SELECTED;
    style.visuals.widgets.hovered.weak_bg_fill = SELECTED;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.active.bg_fill = SELECTED;
    style.visuals.widgets.active.bg_stroke = Stroke::new(2.0_f32, PRIMARY);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.window_corner_radius = egui::CornerRadius::same(14);
    for widgets in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
    ] {
        widgets.corner_radius = egui::CornerRadius::same(7);
    }
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 32.0;
    style.animation_time = 0.0;
    for (kind, size) in [
        (egui::TextStyle::Heading, 20.0),
        (egui::TextStyle::Body, 15.0),
        (egui::TextStyle::Button, 15.0),
        (egui::TextStyle::Small, 13.0),
    ] {
        style
            .text_styles
            .insert(kind, egui::FontId::proportional(size));
    }
    ctx.set_style(style);
}

pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
        .fill(PRIMARY)
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(0.0, 40.0))
}

pub fn surface() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
        .inner_margin(18.0)
}

pub fn muted(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).small().color(MUTED)).wrap());
}

pub fn section(ui: &mut egui::Ui, title: &str, description: &str) {
    ui.label(RichText::new(title).size(18.0).strong());
    if !description.is_empty() {
        muted(ui, description);
    }
    ui.add_space(8.0);
}

pub fn input(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    hint: &str,
    password: bool,
) -> egui::Response {
    let label = ui.label(RichText::new(label).size(14.0).strong());
    ui.add_sized(
        [ui.available_width(), 36.0],
        egui::TextEdit::singleline(value)
            .password(password)
            .hint_text(hint)
            .margin(egui::vec2(10.0, 8.0)),
    )
    .labelled_by(label.id)
}

pub fn notice(ui: &mut egui::Ui, text: &str, error: bool) {
    egui::Frame::new()
        .fill(if error { ERROR_BG } else { SELECTED })
        .corner_radius(8)
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).color(if error { ERROR } else { TEXT }))
                    .wrap(),
            );
        });
}

pub fn envelope(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let rect = egui::Rect::from_center_size(rect.center(), egui::vec2(size * 0.8, size * 0.58));
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(2.0_f32, color),
        egui::StrokeKind::Inside,
    );
    ui.painter().line_segment(
        [
            rect.left_top() + egui::vec2(1.0, 2.0),
            rect.center() + egui::vec2(0.0, 2.0),
        ],
        Stroke::new(2.0_f32, color),
    );
    ui.painter().line_segment(
        [
            rect.right_top() + egui::vec2(-1.0, 2.0),
            rect.center() + egui::vec2(0.0, 2.0),
        ],
        Stroke::new(2.0_f32, color),
    );
}
