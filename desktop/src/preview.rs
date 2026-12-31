//! Explicit terminal link review and in-memory, read-only previews.
use super::*;
use crate::terminal::{Link, LinkClick};
use dgl_core::{
    flow::PaneTarget,
    sftp::{Browser, PreviewData, PreviewFile},
};

#[derive(Clone)]
pub(super) struct Preview {
    source: Source,
    link: Link,
    host: String,
    path: String,
    state: Stage,
    scale: f32,
    formatted: bool,
}

#[derive(Clone)]
enum Source {
    Pane(TabId, PaneTarget),
    Files(workspace::FileId, Arc<Browser>),
    /// A file of an open Vibe project, by the host and the page's scope.
    Vibe(HostProfile, String),
}

#[derive(Clone)]
enum Stage {
    Confirm,
    Reading(Arc<()>),
    Error(String),
    Image(Arc<RenderImage>, u32, u32),
    Text(Rc<Vec<Row>>, ListState),
}

enum Decoded {
    Image(Arc<RenderImage>, u32, u32),
    Document(Vec<Row>),
}

struct Row {
    text: String,
    heading: bool,
    code: bool,
}

fn markdown(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, e)| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

fn rows(bytes: Vec<u8>) -> Vec<Row> {
    let text = String::from_utf8(bytes).expect("core checks UTF-8");
    let mut code = false;
    text.trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|s| {
            let fence = s.starts_with("\u{60}\u{60}\u{60}") || s.starts_with("~~~");
            let heading = !code && s.starts_with('#') && s.trim_start_matches('#').starts_with(' ');
            let row = Row {
                text: s.to_owned(),
                heading,
                code: code || fence,
            };
            if fence {
                code = !code;
            }
            row
        })
        .collect()
}

fn decode(bytes: &[u8]) -> Option<(Arc<RenderImage>, u32, u32)> {
    use image::{ImageFormat, ImageReader, Limits};
    let format = image::guess_format(bytes).ok()?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return None;
    }
    let reader = || ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let (w, h) = reader().into_dimensions().ok()?;
    if w == 0 || h == 0 || w > 8192 || h > 8192 || w * h > 16_000_000 {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    let mut reader = reader();
    reader.limits(limits);
    let mut buffer = reader.decode().ok()?.into_rgba8();
    for pixel in buffer.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some((
        Arc::new(RenderImage::new([image::Frame::new(buffer)])),
        w,
        h,
    ))
}

impl Preview {
    fn current(&self, desktop: &Desktop) -> bool {
        match &self.source {
            Source::Pane(id, target) => desktop.tabs.iter().any(|tab| {
                if tab.id != *id || !desktop.workspace.visible_tabs().contains(id) {
                    return false;
                }
                let state = tab.connection.state();
                state.accepts_pointer() && state.accepts_output(target)
            }),
            Source::Files(id, browser) => desktop.files.get(id).is_some_and(|f| {
                Arc::ptr_eq(browser, &f.browser)
                    && desktop.workspace.visible_tabs().contains(&f.tab)
            }),
            Source::Vibe(_, scope) => desktop.showing_vibe() && desktop.vibe_scope() == *scope,
        }
    }
    /// Whether an image is shown and whether reading failed, once that is known.
    #[cfg(test)]
    pub(super) fn shown(&self) -> Option<(bool, bool)> {
        match self.state {
            Stage::Confirm | Stage::Reading(_) => None,
            Stage::Error(_) => Some((false, true)),
            Stage::Image(..) => Some((true, false)),
            Stage::Text(..) => Some((false, false)),
        }
    }
    pub(super) fn release(&self, cx: &mut Context<Desktop>) {
        if let Stage::Image(data, ..) = &self.state {
            let image = data.clone();
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }
}

impl Desktop {
    pub(super) fn terminal_link(
        &mut self,
        terminal: Entity<Terminal>,
        event: &LinkClick,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        let Some(tab) = self.tabs.iter().find(|t| t.terminal == terminal) else {
            return;
        };
        let preview = Preview {
            source: Source::Pane(tab.id, event.target.clone()),
            link: event.link.clone(),
            host: tab.host.alias.clone(),
            path: event.link.destination().to_owned(),
            state: Stage::Confirm,
            scale: 1.,
            formatted: true,
        };
        if preview.current(self) {
            self.dialog = Some(Dialog::Preview(preview));
            cx.notify();
        }
    }

    pub(super) fn preview_file(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::OpenFile(request)) = &self.dialog else {
            return;
        };
        let Some((id, browser, host)) = self.preview_browser(request) else {
            return;
        };
        let Some(file) = PreviewFile::parse(&request.source).filter(|f| f.path() == request.source)
        else {
            return;
        };
        self.dialog = Some(Dialog::Preview(Preview {
            source: Source::Files(id, browser),
            link: Link::File(file),
            host,
            path: request.source.clone(),
            state: Stage::Confirm,
            scale: 1.,
            formatted: true,
        }));
        self.read_preview(cx);
    }

    /// Reads at once: the user selected this very path in the project.
    pub(super) fn preview_vibe_file(
        &mut self,
        host: HostProfile,
        scope: String,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = PreviewFile::parse(path).filter(|_| self.dialog.is_none()) else {
            return;
        };
        self.dialog = Some(Dialog::Preview(Preview {
            source: Source::Vibe(host.clone(), scope),
            path: file.path().to_owned(),
            link: Link::File(file),
            host: host.alias,
            state: Stage::Confirm,
            scale: 1.,
            formatted: true,
        }));
        self.read_preview(cx);
    }

    fn read_preview(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Preview(p)) = self.dialog.clone() else {
            return;
        };
        if !p.current(self) {
            self.dismiss_dialog(cx);
            self.snackbar.show_snackbar(t("preview.stale"));
            cx.notify();
            return;
        }
        let Link::File(file) = p.link else {
            return;
        };
        let (browser, pane) = match p.source {
            Source::Pane(id, target) => {
                let tab = self.tabs.iter().find(|t| t.id == id).unwrap();
                let host = tab.host.clone();
                let session = tab.connection.state().session.clone();
                let pane = target.pane_id;
                let browser = if host.id == local_host::ID {
                    None
                } else {
                    let Some((cred, trust)) = self.credentials(&host, cx) else {
                        return;
                    };
                    Some(Arc::new(Browser::new(
                        host,
                        cred,
                        trust,
                        session,
                        Some(pane.clone()),
                    )))
                };
                (browser, pane)
            }
            Source::Files(_, browser) => (Some(browser), String::new()),
            Source::Vibe(host, _) if host.id == local_host::ID => (None, String::new()),
            Source::Vibe(host, _) => {
                let Some((cred, trust)) = self.credentials(&host, cx) else {
                    return;
                };
                let browser = Browser::new(host, cred, trust, None, None);
                (Some(Arc::new(browser)), String::new())
            }
        };
        let Some(Dialog::Preview(p)) = &mut self.dialog else {
            return;
        };
        let token = Arc::new(());
        p.state = Stage::Reading(token.clone());
        let image = file.image;
        let line = file.line;
        let task = self.runtime.spawn(async move {
            let PreviewData { path, bytes } = match browser {
                Some(browser) => browser.preview(&file).await,
                None => file.local(Default::default(), &pane).await,
            }
            .map_err(|e| e.to_string())?;
            tokio::task::spawn_blocking(move || {
                if image {
                    decode(&bytes)
                        .map(|(image, w, h)| (path, Decoded::Image(image, w, h)))
                        .ok_or_else(|| t("preview.image_error").to_owned())
                } else {
                    Ok((path, Decoded::Document(rows(bytes))))
                }
            })
            .await
            .map_err(|e| e.to_string())?
        });
        cx.spawn(async move |view, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = view.update(cx, |s, cx| {
                let Some(Dialog::Preview(current)) = &s.dialog else {
                    return;
                };
                if !matches!(&current.state,Stage::Reading(active) if Arc::ptr_eq(active,&token)) {
                    return;
                }
                let valid = current.current(s);
                let Some(Dialog::Preview(p)) = &mut s.dialog else {
                    return;
                };
                p.state = match result {
                    _ if !valid => Stage::Error(t("preview.stale").into()),
                    Err(e) => Stage::Error(e),
                    Ok((path, content)) => {
                        p.path = path;
                        match content {
                            Decoded::Image(img, w, h) => Stage::Image(img, w, h),
                            Decoded::Document(rows) => {
                                let state =
                                    ListState::new(rows.len(), ListAlignment::Top, px(150.));
                                if let Some(n) = line {
                                    state.scroll_to(ListOffset {
                                        item_ix: (n as usize).min(rows.len()).saturating_sub(4),
                                        offset_in_item: px(0.),
                                    });
                                }
                                Stage::Text(Rc::new(rows), state)
                            }
                        }
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn preview_dialog(
        &self,
        p: Preview,
        mut body: Stateful<Div>,
        mut footer: Div,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>, Div) {
        let path = p.path.clone();
        let web = matches!(p.link, Link::Web(_));
        let number = if let Link::File(f) = &p.link {
            f.line
        } else {
            None
        };
        body = body
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(self.palette.muted))
                    .child(p.host),
            )
            .child(div().text_sm().child(match number {
                Some(n) => format!("{path}:{n}"),
                None => path.clone(),
            }));
        footer = footer.flex_wrap().child(self.button(
            "preview-copy",
            if web {
                t("terminal.copy_link")
            } else {
                t("preview.copy")
            },
            cx,
            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone())),
        ));
        let height = (f32::from(window.viewport_size().height) - 265.).clamp(120., 530.);
        match p.state {
            Stage::Confirm => {
                footer = footer.child(
                    self.button(
                        "preview-accept",
                        if web {
                            t("preview.link")
                        } else {
                            t("preview.open")
                        },
                        cx,
                        move |s, _, cx| {
                            if let Link::Web(url) = &p.link {
                                cx.open_url(url);
                                s.dismiss_dialog(cx);
                            } else {
                                s.read_preview(cx);
                            }
                        },
                    )
                    .bg(rgb(self.palette.selection)),
                );
            }
            Stage::Reading(_) => body = body.child(t("preview.loading")),
            Stage::Error(e) => {
                body = body.child(div().text_color(rgb(self.palette.danger)).child(e))
            }
            Stage::Image(image, w, h) => {
                let width = (f32::from(window.viewport_size().width) - 86.).clamp(100., 862.);
                let scale = (width / w as f32).min(height / h as f32).min(1.) * p.scale;
                body = body
                    .child(
                        div()
                            .text_xs()
                            .child(format!("{w} × {h}  ·  {:.0}%", 100. * scale)),
                    )
                    .child(
                        div()
                            .id("preview-canvas")
                            .debug_selector(|| "preview-canvas".into())
                            .w_full()
                            .h(px(height))
                            .flex_none()
                            .overflow_scroll()
                            .bg(rgb(self.palette.bg))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .min_w_full()
                                    .min_h_full()
                                    .w(px(w as f32 * scale))
                                    .h(px(h as f32 * scale))
                                    .child(
                                        img(image)
                                            .flex_none()
                                            .w(px(w as f32 * scale))
                                            .h(px(h as f32 * scale)),
                                    ),
                            ),
                    );
                for (id, label, ratio) in [
                    ("out", "−", 0.8),
                    ("fit", t("preview.fit"), 0.),
                    ("in", "+", 1.25),
                ] {
                    footer = footer.child(self.button(
                        format!("preview-{id}"),
                        label,
                        cx,
                        move |s, _, cx| {
                            if let Some(Dialog::Preview(p)) = &mut s.dialog {
                                p.scale = if ratio == 0. {
                                    1.
                                } else {
                                    (p.scale * ratio).clamp(0.25, 16.)
                                };
                                cx.notify();
                            }
                        },
                    ));
                }
            }
            Stage::Text(rows, state) => {
                let md = markdown(&p.path);
                let formatted = md && p.formatted;
                if md {
                    footer = footer.child(self.button(
                        "preview-toggle",
                        if formatted {
                            t("preview.raw")
                        } else {
                            t("preview.rendered")
                        },
                        cx,
                        |s, _, cx| {
                            if let Some(Dialog::Preview(p)) = &mut s.dialog {
                                p.formatted = !p.formatted;
                                if let Stage::Text(rows, state) = &p.state {
                                    state.reset(rows.len());
                                }
                                cx.notify();
                            }
                        },
                    ));
                }
                let colors = self.palette;
                body = body.child(
                    list(state, move |i, _, _| {
                        let row = &rows[i];
                        let title = formatted && row.heading;
                        let text = if title {
                            row.text.trim_start_matches('#').trim_start()
                        } else {
                            &row.text
                        };
                        let highlighted = number == Some((i + 1) as u32);
                        div()
                            .flex()
                            .w_full()
                            .min_h(px(21.))
                            .gap_2()
                            .px_2()
                            .when(formatted && row.code, |d| d.bg(rgb(colors.bg)))
                            .when(highlighted, |d| d.bg(rgb(colors.selection)))
                            .when(!formatted, |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .w(px(48.))
                                        .flex_none()
                                        .text_color(rgb(colors.muted))
                                        .child((i + 1).to_string()),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .when(title, |d| {
                                        d.text_lg().font_weight(FontWeight::BOLD).py_1()
                                    })
                                    .child(text.to_owned()),
                            )
                            .into_any_element()
                    })
                    .w_full()
                    .h(px(height))
                    .flex_none(),
                );
            }
        }
        (body, footer)
    }
}

#[cfg(test)]
mod tests {
    use super::{decode, rows};
    #[test]
    fn raster_and_markdown_do_not_load_external_resources() {
        assert!(decode(b"<svg/>").is_none());
        assert!(decode(b"not an image").is_none());
        let (_, w, h) = decode(include_bytes!("../../assets/app-icon/linux-48.png")).unwrap();
        assert_eq!((w, h), (48, 48));
        let doc = rows(
            b"# heading\r\n~~~\r\n# code\r\n~~~\n![alt](https://example.org/logo.png)".to_vec(),
        );
        assert_eq!(doc.len(), 5);
        assert!(doc[0].heading && !doc[2].heading && doc[2].code);
        assert!(!doc[4].code);
    }
}
