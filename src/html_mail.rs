//! Email HTML is isolated in a child WebView2, with active content removed,
//! JavaScript disabled and network access restricted by a document CSP.
use anyhow::Result;
use base64::Engine;
use eframe::egui;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wry::WebViewBuilderExtWindows;
pub type MessageKey = (u64, u64, u32, bool, bool);
pub type RenderTarget<'a> = (egui::Rect, f32, MessageKey, &'a str);

pub fn sanitize(html: &str) -> String {
    ammonia::Builder::default()
        .add_tags(["style", "font", "center"])
        .rm_clean_content_tags(["style"])
        .add_generic_attributes(["style", "class", "align", "bgcolor", "width", "height"])
        .add_tag_attributes("font", ["color", "face", "size"])
        .add_tag_attributes("table", ["cellpadding", "cellspacing", "border"])
        .rm_tag_attributes("a", ["target"])
        .add_url_schemes(["data"])
        .url_relative(ammonia::UrlRelative::Deny)
        .clean(html)
        .to_string()
}

pub fn document(html: &str, remote_images: bool, readable_font: bool) -> String {
    let images = if remote_images {
        "data: https: http:"
    } else {
        "data:"
    };
    let font_override = if readable_font {
        "<style>html body,html body *{font-family:'Segoe UI',Tahoma,Arial,sans-serif!important}</style>"
    } else {
        ""
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src {images}; font-src 'none'; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>html{{background:#fff;color-scheme:light}}body{{margin:16px;font-family:'Segoe UI',Arial,sans-serif;font-size:16px;line-height:1.5;overflow-wrap:anywhere}}img{{max-width:100%;height:auto}}table{{max-width:100%}}pre{{white-space:pre-wrap}}a{{color:#2453bf}}*{{box-sizing:border-box}}</style>
</head><body>{html}{font_override}</body></html>"#
    )
}

#[derive(Default)]
pub struct Viewer {
    view: Option<wry::WebView>,
    key: Option<MessageKey>,
    visible: bool,
    loading: Rc<Cell<bool>>,
    last_bounds: Option<(i32, i32, u32, u32)>,
    failed: bool,
    document_url: Rc<RefCell<String>>,
    pub error: Option<String>,
}

impl Viewer {
    pub fn invalidate(&mut self) {
        self.key = None;
        self.failed = false;
        self.error = None;
    }
    pub fn sync(
        &mut self,
        ctx: &egui::Context,
        parent: &eframe::Frame,
        target: Option<RenderTarget<'_>>,
    ) -> Result<()> {
        let Some((rect, scale, key, html)) = target else {
            if self.visible {
                if let Some(view) = &self.view {
                    view.set_visible(false)?;
                    let _ = view.focus_parent();
                }
                self.visible = false;
            }
            return Ok(());
        };
        if self.key != Some(key) {
            self.failed = false;
            self.error = None;
        }
        if self.failed {
            return Ok(());
        }
        let physical = (
            (rect.min.x * scale).round() as i32,
            (rect.min.y * scale).round() as i32,
            (rect.width() * scale).max(1.0) as u32,
            (rect.height() * scale).max(1.0) as u32,
        );
        let bounds = wry::Rect {
            position: wry::dpi::PhysicalPosition::new(
                (rect.min.x * scale).round() as i32,
                (rect.min.y * scale).round() as i32,
            )
            .into(),
            size: wry::dpi::PhysicalSize::new(
                (rect.width() * scale).max(1.0) as u32,
                (rect.height() * scale).max(1.0) as u32,
            )
            .into(),
        };
        let result = (|| -> Result<()> {
            if self.key != Some(key) || self.view.is_none() {
                // NavigateToString is asynchronous. Never expose the previous document
                // and serialize loads so an older completion cannot reveal a newer request.
                if self.visible {
                    self.view.as_ref().unwrap().set_visible(false)?;
                    self.visible = false;
                }
                if self.loading.get() {
                    return Ok(());
                }
                let content = document(html, key.3, key.4);
                // Some WebView2 runtimes report NavigateToString as a data URL,
                // others as about:blank. Trust only the document we generated.
                *self.document_url.borrow_mut() = document_url(&content);
                if self.view.is_none() {
                    let loading = self.loading.clone();
                    let repaint = ctx.clone();
                    let trusted = self.document_url.clone();
                    self.view = Some(
                        wry::WebViewBuilder::new()
                            .with_background_color((255, 255, 255, 255))
                            .with_theme(wry::Theme::Light)
                            .with_additional_browser_args("--disable-gpu")
                            .with_javascript_disabled()
                            .with_incognito(true)
                            .with_devtools(false)
                            .with_focused(false)
                            .with_visible(false)
                            .with_on_page_load_handler(move |event, _| {
                                if matches!(event, wry::PageLoadEvent::Finished) {
                                    loading.set(false);
                                    repaint.request_repaint();
                                }
                            })
                            .with_bounds(bounds)
                            .with_navigation_handler(move |url| {
                                if is_document_navigation(&url, &trusted.borrow()) {
                                    return true;
                                }
                                // Meta refresh, scripts, forms, frames and base tags were
                                // removed; the remaining navigations are user links.
                                if url.starts_with("https://") || url.starts_with("http://") {
                                    let _ = webbrowser::open(&url);
                                }
                                false
                            })
                            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                            .build_as_child(parent)?,
                    );
                }
                self.loading.set(true);
                self.view.as_ref().unwrap().load_html(&content)?;
                self.key = Some(key);
            }
            let view = self.view.as_ref().unwrap();
            if self.last_bounds != Some(physical) {
                view.set_bounds(bounds)?;
                self.last_bounds = Some(physical);
            }
            if !self.visible && !self.loading.get() {
                view.set_visible(true)?;
                self.visible = true;
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.key = Some(key);
            self.loading.set(false);
            self.error = Some(error.to_string());
            self.failed = true;
            if let Some(view) = &self.view {
                let _ = view.set_visible(false);
            }
            self.visible = false;
            return Err(error);
        }
        Ok(())
    }
}

fn document_url(content: &str) -> String {
    format!(
        "data:text/html;charset=utf-8;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(content)
    )
}

fn is_document_navigation(url: &str, trusted: &str) -> bool {
    url == "about:blank"
        || url.starts_with("about:blank#")
        || (!trusted.is_empty()
            && url
                .strip_prefix(trusted)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('#')))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readable_font_can_be_disabled_without_changing_email_content() {
        let html = "<p style=\"font-family:Times New Roman;color:red\">Thư tiếng Việt</p>";
        let readable = document(html, false, true);
        assert!(readable.contains("font-family:'Segoe UI',Tahoma,Arial,sans-serif!important"));
        assert!(readable.contains(html));
        assert!(!document(html, false, false).contains("sans-serif!important"));
    }
    #[test]
    fn allows_only_generated_document_and_its_anchors() {
        let first = document_url(&document("<p>First</p>", false, false));
        let next = document_url(&document("<p>Next</p>", false, false));
        assert!(is_document_navigation("about:blank", &first));
        assert!(is_document_navigation(&first, &first));
        assert!(is_document_navigation(&format!("{first}#section"), &first));
        for blocked in [
            &next,
            "data:text/html,<script>alert(1)</script>",
            "https://example.com",
            "javascript:alert(1)",
        ] {
            assert!(!is_document_navigation(blocked, &first));
        }
        assert!(!is_document_navigation(&first, &next));
        assert!(!is_document_navigation("data:text/html,", ""));
    }
    #[test]
    fn retains_mail_formatting_and_removes_active_content() {
        let cleaned = sanitize(
            r#"<style>.title{color:red}</style><p class="title" style="color:#e00;font-weight:bold" onclick="bad()">Hello</p><font color="blue">Team</font><table><tr><td>Cell</td></tr></table><script>alert(1)</script><meta http-equiv="refresh" content="0;url=https://bad.example"><iframe src="https://bad.example"></iframe><a href="javascript:bad()">link</a>"#,
        );
        assert!(cleaned.contains("color:#e00"));
        assert!(cleaned.contains("<style>"));
        assert!(cleaned.contains("<table>"));
        assert!(cleaned.contains("<font color=\"blue\">"));
        for blocked in ["onclick", "<script", "<iframe", "<meta", "javascript:"] {
            assert!(!cleaned.contains(blocked), "{blocked}");
        }
    }
    #[test]
    fn remote_images_require_opt_in_but_inline_images_work() {
        let html = sanitize(
            "<img src=\"data:image/png;base64,AAAA\"><img src=\"https://example.com/pixel.png\">",
        );
        assert!(html.contains("data:image/png"));
        assert!(document(&html, false, true).contains("img-src data:;"));
        assert!(document(&html, true, true).contains("img-src data: https: http:;"));
        assert!(document(&html, true, true).contains("script-src 'none'"));
    }
}
