//! Saved text belongs to the app, while the editor and its selection belong to a tab.
use super::*;
use jiff::ZonedDateTime;

pub(crate) const PANEL_WIDTH: f32 = 600.;
const REMOVE_WIDTH: f32 = 84.;

struct Entry {
    text: SharedString,
    saved_at: ZonedDateTime,
}

pub(crate) struct History {
    entries: Vec<Entry>,
    limit: usize,
}

impl History {
    pub(crate) fn new(limit: i32) -> Self {
        let mut history = Self {
            entries: Vec::new(),
            limit: 0,
        };
        history.set_limit(limit);
        history
    }

    pub(crate) fn set_limit(&mut self, limit: i32) {
        let range = dgl_core::model::COMPOSER_HISTORY_RANGE;
        self.limit = limit.clamp(*range.start(), *range.end()) as usize;
        self.entries.truncate(self.limit);
    }

    fn remove(&mut self, text: &str) {
        self.entries.retain(|e| e.text.as_ref() != text);
    }

    pub(crate) fn save(&mut self, text: SharedString) {
        self.remove(&text);
        self.entries.insert(
            0,
            Entry {
                text,
                saved_at: ZonedDateTime::now(),
            },
        );
        self.entries.truncate(self.limit);
    }

    #[cfg(test)]
    pub(crate) fn texts(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.text.as_ref()).collect()
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Page {
    Editor,
    List,
    ConfirmClear,
}

impl Composer {
    pub(crate) fn modal(&self) -> (&'static str, Vec<Entity<TextInput>>) {
        match self.page {
            Page::Editor => ("compose", vec![self.input.clone()]),
            Page::List => ("composer-history", vec![]),
            Page::ConfirmClear => ("composer-clear", vec![]),
        }
    }

    pub(crate) fn dismiss_label(&self) -> &'static str {
        match self.page {
            Page::Editor => t("input.hide"),
            Page::List => t("common.back"),
            Page::ConfirmClear => t("common.cancel"),
        }
    }

    pub(super) fn back(&mut self) -> bool {
        self.page = match self.page {
            Page::Editor => return false,
            Page::List => Page::Editor,
            Page::ConfirmClear => Page::List,
        };
        true
    }
}

impl Desktop {
    pub(crate) fn composer_dialog(
        &self,
        id: TabId,
        mut body: Stateful<Div>,
        mut footer: Div,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>, Div) {
        let composer = &self.composers[&id];
        let entries = &self.composer_history.entries;
        let title = tr!("input.saved_texts", entries.len());
        match composer.page {
            Page::Editor => {
                body = body.child(self.render_composer(id, cx));
                let pending = composer.pending.is_some();
                let text = &composer.input.read(cx).content;
                let can_save = !pending && !text.trim().is_empty();
                let can_send = !pending && !text.is_empty();
                let left = div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        self.button(
                            "composer-save",
                            t("input.save_clear"),
                            cx,
                            move |s, w, cx| {
                                let composer = s.composers.get_mut(&id).unwrap();
                                let text = composer.input.read(cx).content.clone();
                                if composer.pending.is_some() || text.trim().is_empty() {
                                    return;
                                }
                                s.composer_history.save(text);
                                composer.error = None;
                                composer
                                    .input
                                    .update(cx, |input, cx| input.set_content("", cx));
                                w.focus(&composer.input.focus_handle(cx));
                            },
                        )
                        .when(!can_save, settings_ui::settings_disabled),
                    )
                    .child(
                        self.button("composer-history", title, cx, move |s, _, cx| {
                            let composer = s.composers.get_mut(&id).unwrap();
                            if composer.pending.is_none() {
                                composer
                                    .input
                                    .update(cx, |input, cx| input.end_composition(cx));
                                composer.page = Page::List;
                            }
                        })
                        .when(pending, settings_ui::settings_disabled),
                    );
                let right = footer
                    .flex_shrink_0()
                    .child(
                        self.button(
                            "send-composer",
                            if pending {
                                t("input.sending")
                            } else {
                                t("input.send")
                            },
                            cx,
                            |s, _, cx| s.send_composer(false, cx),
                        )
                        .when(!can_send, settings_ui::settings_disabled),
                    )
                    .child(
                        self.button("send-composer-enter", t("input.send"), cx, |s, _, cx| {
                            s.send_composer(true, cx)
                        })
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(UiIcon::Enter.render(self.palette.fg))
                        .native_tooltip(t("input.send_with_enter"))
                        .when(!can_send, settings_ui::settings_disabled),
                    );
                footer = div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .when(window.viewport_size().width < px(PANEL_WIDTH), |d| {
                        d.flex_col()
                    })
                    .child(left)
                    .child(right);
            }
            Page::List => {
                body = body.child(div().text_xl().child(title));
                if entries.is_empty() {
                    body = body.child(
                        div()
                            .debug_selector(|| "composer-empty".into())
                            .child(t("input.saved_empty")),
                    );
                } else {
                    body = body.child(
                        div()
                            .text_sm()
                            .text_color(rgb(self.palette.muted))
                            .child(t("input.saved_hint")),
                    );
                    for (index, entry) in entries.iter().enumerate() {
                        body = body.child(self.saved_row(id, index, entry, window, cx));
                    }
                }
                footer = footer.child(
                    self.button(
                        "composer-clear",
                        t("input.saved_clear"),
                        cx,
                        move |s, _, _| {
                            if !s.composer_history.entries.is_empty() {
                                s.composers.get_mut(&id).unwrap().page = Page::ConfirmClear;
                            }
                        },
                    )
                    .when(entries.is_empty(), settings_ui::settings_disabled),
                );
            }
            Page::ConfirmClear => {
                body = body.child(div().text_xl().child(t("input.saved_confirm")));
                footer = footer.child(
                    self.button(
                        "composer-confirm-clear",
                        t("input.saved_clear"),
                        cx,
                        move |s, _, _| {
                            s.composer_history.entries.clear();
                            s.composers.get_mut(&id).unwrap().page = Page::List;
                        },
                    )
                    .text_color(rgb(self.palette.danger)),
                );
            }
        }
        (body, footer)
    }

    fn saved_row(
        &self,
        id: TabId,
        index: usize,
        entry: &Entry,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        // The overlay and panel use p_6 and p_4. Leave room for the row gap, borders and button padding.
        let rem = window.rem_size();
        let panel = px(PANEL_WIDTH).min(window.viewport_size().width - rem * 3.);
        let width = (panel - rem * 3. - px(REMOVE_WIDTH + 12.)).max(px(1.));
        let preview = preview(&entry.text, width, window);
        let text = entry.text.clone();
        let remove = text.clone();
        let tooltip = FullText {
            text: text.clone(),
            palette: self.palette,
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_shrink_0()
            .child(
                self.button_base(format!("composer-insert-{index}"), cx, move |s, w, cx| {
                    let composer = s.composers.get_mut(&id).unwrap();
                    if composer.pending.is_some() {
                        return;
                    }
                    composer.input.update(cx, |input, cx| {
                        input.replace_text_in_range(None, &text, w, cx)
                    });
                    composer.error = None;
                    composer.page = Page::Editor;
                })
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .hoverable_tooltip(move |_, cx| cx.new(|_| tooltip.clone()).into())
                .child(
                    div()
                        .debug_selector(move || format!("composer-preview-{index}"))
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(preview),
                )
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(rgb(self.palette.muted))
                        .child(entry.saved_at.strftime("%Y-%m-%d %H:%M:%S").to_string()),
                ),
            )
            .child(
                self.button(
                    format!("composer-remove-{index}"),
                    t("input.saved_remove"),
                    cx,
                    move |s, _, _| {
                        s.composer_history.remove(&remove);
                    },
                )
                .w(px(REMOVE_WIDTH))
                .text_center(),
            )
    }
}

// GPUI's line clamp limits soft wraps only. Account for explicit newlines too, and reserve
// space for an ellipsis on the last visible line without splitting a grapheme.
fn preview(text: &str, width: Pixels, window: &Window) -> String {
    let mut style = window.text_style();
    style.font_family = platform::UI_FONT.into();
    let layout = |line: &str| {
        window
            .text_system()
            .layout_line(line, px(14.), &[style.to_run(line.len())], None)
    };
    let mut result = String::new();
    let mut rest = text;
    for row in 0..2 {
        let line = rest.split('\n').next().unwrap();
        // Bound shaping work for long pastes while keeping complete graphemes.
        let sample = &line[..line
            .grapheme_indices(true)
            .nth(256)
            .map_or(line.len(), |(i, _)| i)];
        let shaped = layout(sample);
        let end = |available| {
            let index = shaped.index_for_x(available).unwrap_or(sample.len());
            if index == sample.len() {
                index
            } else {
                sample
                    .grapheme_indices(true)
                    .take_while(|(i, _)| *i <= index)
                    .last()
                    .map_or(0, |(i, _)| i)
            }
        };
        let len = end(width);
        if len == rest.len() {
            result.push_str(rest);
            break;
        }
        if row == 1 {
            result.push_str(&line[..end(width - layout("…").width)]);
            result.push('…');
        } else {
            result.push_str(&line[..len]);
            result.push('\n');
            rest = &rest[len + usize::from(len == line.len())..];
        }
    }
    result
}

#[derive(Clone)]
struct FullText {
    text: SharedString,
    palette: theme::Palette,
}

impl Render for FullText {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        div()
            .id("composer-tooltip")
            .debug_selector(|| "composer-tooltip".into())
            .w(px(420.).min(viewport.width * 0.8))
            .max_h(px(260.).min(viewport.height * 0.5))
            .overflow_y_scroll()
            .occlude()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(self.palette.line))
            .bg(rgb(self.palette.panel))
            .text_color(rgb(self.palette.fg))
            .text_sm()
            .child(
                div()
                    .debug_selector(|| "composer-tooltip-text".into())
                    .child(self.text.clone()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{History, preview};
    use gpui::{TestAppContext, px};

    #[test]
    fn exact_duplicates_refresh_the_timestamp_and_move_to_the_top() {
        let mut history = History::new(100);
        for n in 0..55 {
            history.save(n.to_string().into());
        }
        assert_eq!(history.entries.len(), 50);
        history.save(" 한글😀\n".into());
        history.entries[0].saved_at -= std::time::Duration::from_secs(86_400);
        let first = history.entries[0].saved_at.clone();
        history.save("한글😀".into());
        history.save(" 한글😀\n".into());
        assert!(history.entries[0].saved_at > first);
        assert_eq!(&history.texts()[..3], [" 한글😀\n", "한글😀", "54"]);
        history.set_limit(-1);
        assert_eq!(history.texts(), [" 한글😀\n"]);
        history.remove(" 한글😀\n");
        assert!(history.entries.is_empty());
    }

    #[gpui::test]
    fn preview_ellipsizes_explicit_breaks_and_soft_wraps(cx: &mut TestAppContext) {
        let (_, ui) = crate::ui_tests::setup(cx);
        ui.update(|w, _| {
            assert_eq!(preview("한글😀\n끝", px(300.), w), "한글😀\n끝");
            assert_eq!(preview("첫\n둘\n셋", px(300.), w), "첫\n둘…");
            let long = preview(&"한글😀".repeat(300), px(80.), w);
            assert_eq!(long.lines().count(), 2);
            assert!(long.ends_with('…'));
        });
    }
}
